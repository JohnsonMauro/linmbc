//! Device I/O: grab physical mice, write the translated frames to two uinput
//! devices. The translation itself is `linmbc_core::translator` (unit-tested);
//! this file is exercised by hand and in games.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::path::Path;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use evdev::raw_stream::RawDevice;
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, BusType, InputEvent, InputId, KeyCode, RelativeAxisCode};
use linmbc_core::actions::ActionRunner;
use linmbc_core::devices::{MouseNode, SYSFS_ROOT, find_mice};
use linmbc_core::keys::code::{BTN_LEFT, BTN_TASK};
use linmbc_core::keys::{Code, keyboard_keys};
use linmbc_core::profile::Action;
use linmbc_core::service::{Devices, Grab, GrabError, OpenError};
use linmbc_core::translator::{
    ButtonRecord, Clock, EV_SYN, FrameTranslator, InEvent, OutEvent, Target,
};

/// `REL_X, REL_Y, REL_HWHEEL, REL_WHEEL, REL_WHEEL_HI_RES, REL_HWHEEL_HI_RES`: static
/// virtual-mouse capabilities, so hotplugged mice never need a new device.
const MOUSE_AXES: [u16; 6] = [0, 1, 6, 8, 11, 12];
/// python-evdev's `UInput` defaults: a different id would look like a new device
/// to `KWin`, and per-device settings (pointer speed) would not follow.
const VIRTUAL_ID: (u16, u16, u16) = (1, 1, 1);

/// The virtual mouse and keyboard every grabbed mouse writes into.
#[derive(Debug)]
pub struct UInputSink {
    mouse: VirtualDevice,
    keyboard: VirtualDevice,
    /// Events of the frame being built, per device, until its SYN.
    pending_mouse: Vec<InputEvent>,
    pending_keyboard: Vec<InputEvent>,
}

impl UInputSink {
    pub fn new() -> io::Result<Self> {
        let id = InputId::new(BusType::BUS_USB, VIRTUAL_ID.0, VIRTUAL_ID.1, VIRTUAL_ID.2);
        let buttons: AttributeSet<KeyCode> = (BTN_LEFT..=BTN_TASK).map(KeyCode::new).collect();
        let axes: AttributeSet<RelativeAxisCode> =
            MOUSE_AXES.iter().map(|&a| RelativeAxisCode(a)).collect();
        let mouse = VirtualDevice::builder()?
            .name("LinMBC virtual mouse")
            .input_id(id.clone())
            .with_keys(&buttons)?
            .with_relative_axes(&axes)?
            .build()?;
        let keys: AttributeSet<KeyCode> = keyboard_keys().map(KeyCode::new).collect();
        let keyboard = VirtualDevice::builder()?
            .name("LinMBC virtual keyboard")
            .input_id(id.clone())
            .with_keys(&keys)?
            .build()?;
        Ok(Self {
            mouse,
            keyboard,
            pending_mouse: Vec::new(),
            pending_keyboard: Vec::new(),
        })
    }

    /// Write translated events; each SYN closes its device's frame
    /// (`VirtualDevice::emit` adds the `SYN_REPORT` itself).
    pub fn write(&mut self, events: &[OutEvent]) -> io::Result<()> {
        for event in events {
            let (pending, device) = match event.target {
                Target::Mouse => (&mut self.pending_mouse, &mut self.mouse),
                Target::Keyboard => (&mut self.pending_keyboard, &mut self.keyboard),
            };
            if event.kind == EV_SYN {
                device.emit(pending)?;
                pending.clear();
            } else {
                pending.push(InputEvent::new(event.kind, event.code, event.value));
            }
        }
        Ok(())
    }
}

/// One physical mouse, grabbed exclusively; its frames go through its translator.
#[derive(Debug)]
pub struct GrabbedMouse {
    node: MouseNode,
    device: RawDevice,
    translator: FrameTranslator,
    sink: Rc<RefCell<UInputSink>>,
}

impl GrabbedMouse {
    pub fn open(
        node: &MouseNode,
        actions: HashMap<Code, Action>,
        sink: Rc<RefCell<UInputSink>>,
        clock: Clock,
    ) -> Result<Self, OpenError> {
        let io_error = |e: io::Error| OpenError::Io(e.to_string());
        let mut device = RawDevice::open(&node.path).map_err(io_error)?;
        set_nonblocking(&device).map_err(io_error)?;
        device.grab().map_err(io_error)?;
        // checked after grabbing, so a press racing the grab is seen too
        let held = device.get_key_state().map_err(io_error)?;
        if held.iter().next().is_some() {
            let _ = device.ungrab();
            return Err(OpenError::ButtonsHeld);
        }
        let translator = FrameTranslator::new(ActionRunner::new(actions), clock);
        Ok(Self {
            node: node.clone(),
            device,
            translator,
            sink,
        })
    }

    fn write(&mut self, events: &[OutEvent]) -> Result<(), GrabError> {
        if events.is_empty() {
            return Ok(());
        }
        self.sink
            .borrow_mut()
            .write(events)
            .map_err(|e| GrabError::Unexpected(format!("writing to the virtual devices: {e}")))
    }
}

fn set_nonblocking(device: &RawDevice) -> io::Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let flags = fcntl_getfl(device.as_fd())?;
    fcntl_setfl(device.as_fd(), flags | OFlags::NONBLOCK)?;
    Ok(())
}

fn seconds(event: &InputEvent) -> f64 {
    event
        .timestamp()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl Grab for GrabbedMouse {
    fn node(&self) -> &MouseNode {
        &self.node
    }

    fn fd(&self) -> i32 {
        self.device.as_raw_fd()
    }

    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.device.as_fd()
    }

    /// Forward every pending event. The fd is non-blocking: `WouldBlock` means
    /// nothing is pending, which must not look like a lost device.
    fn pump(&mut self) -> Result<Vec<ButtonRecord>, GrabError> {
        loop {
            let events: Vec<InputEvent> = match self.device.fetch_events() {
                Ok(events) => events.collect(),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(GrabError::Lost(e.to_string())),
            };
            if events.is_empty() {
                break;
            }
            for event in events {
                let input = InEvent {
                    kind: event.event_type().0,
                    code: event.code(),
                    value: event.value(),
                    timestamp: seconds(&event),
                };
                let out = self.translator.feed(input);
                self.write(&out)?;
            }
        }
        Ok(self.translator.take_button_records())
    }

    fn tick(&mut self) -> Result<(), GrabError> {
        let out = self.translator.tick();
        self.write(&out)
    }

    fn next_deadline(&self) -> Option<f64> {
        self.translator.next_deadline()
    }

    fn set_actions(&mut self, actions: HashMap<Code, Action>) -> Result<(), GrabError> {
        let out = self.translator.set_actions(actions);
        self.write(&out)
    }

    /// Release held outputs, then the grab. Safe on an unplugged device.
    fn close(&mut self) {
        let out = self.translator.release_all();
        let _ = self.write(&out);
        let _ = self.device.ungrab();
    }
}

/// Real devices: sysfs discovery, evdev grabs and one lazily created sink.
#[derive(Debug)]
pub struct EvdevDevices {
    sink: Option<Rc<RefCell<UInputSink>>>,
    clock: fn() -> f64,
}

impl EvdevDevices {
    pub fn new(clock: fn() -> f64) -> Self {
        Self { sink: None, clock }
    }

    fn sink(&mut self) -> io::Result<Rc<RefCell<UInputSink>>> {
        if let Some(sink) = &self.sink {
            return Ok(Rc::clone(sink));
        }
        let sink = Rc::new(RefCell::new(UInputSink::new()?));
        self.sink = Some(Rc::clone(&sink));
        Ok(sink)
    }
}

impl Devices for EvdevDevices {
    fn find_mice(&mut self) -> Vec<MouseNode> {
        find_mice(None, Path::new(SYSFS_ROOT))
    }

    fn open(
        &mut self,
        node: &MouseNode,
        actions: HashMap<Code, Action>,
    ) -> Result<Box<dyn Grab>, OpenError> {
        let sink = self
            .sink()
            .map_err(|e| OpenError::Io(format!("virtual devices: {e}")))?;
        let clock = self.clock;
        let grab = GrabbedMouse::open(node, actions, sink, Box::new(clock))?;
        Ok(Box::new(grab))
    }
}
