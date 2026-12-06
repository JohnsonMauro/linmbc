//! Where the open window answers on the session bus (one window at a time, see
//! `linmbc_gui::instance`): a second launch calls `Raise` there, and the daemon
//! calls `Quit` before it stops on request (the tray's "Quit").

pub const NAME: &str = "io.github.johnsonmauro.LinMBC.Window";
pub const PATH: &str = "/io/github/johnsonmauro/LinMBC/Window";
pub const INTERFACE: &str = "io.github.johnsonmauro.LinMBC.Window";
