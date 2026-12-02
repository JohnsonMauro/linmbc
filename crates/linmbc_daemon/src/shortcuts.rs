//! Global shortcuts through KDE's kglobalaccel (D-Bus `org.kde.kglobalaccel`):
//! "turn remapping on/off" and "next profile". They are registered without
//! default keys — a game may use any combination — so they appear under
//! `LinMBC` in System Settings → Shortcuts, where the user picks the keys.
//!
//! Protocol (kglobalaccel 6.32, introspected 2026-12-01; flag values from
//! kglobalaccel's `kglobalaccel_p.h`): `doRegister(as actionId)`, then
//! `setShortcutKeys(as actionId, a(ai) keys, u flags)` with `SetPresent` so the
//! keys saved by the user are loaded and active; presses arrive as
//! `globalShortcutPressed(s component, s action, x timestamp)` on the object
//! `getComponent(component)` returns.

use futures_util::StreamExt;
use linmbc_core::i18n::tr_in;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath};

use crate::bus::{Command, Mailbox};

const SERVICE: &str = "org.kde.kglobalaccel";
const PATH: &str = "/kglobalaccel";
const INTERFACE: &str = "org.kde.KGlobalAccel";
const COMPONENT_INTERFACE: &str = "org.kde.kglobalaccel.Component";
const COMPONENT: &str = "linmbc";
const COMPONENT_NAME: &str = "LinMBC";
/// kglobalaccel's `SetShortcutFlag::SetPresent`: the action is active (its keys work).
const SET_PRESENT: u32 = 2;

/// Action id, catalog key of its name in System Settings.
const ACTIONS: [(&str, &str); 2] = [
    ("toggle-remapping", "shortcut.toggle"),
    ("next-profile", "shortcut.next_profile"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    ToggleRemapping,
    NextProfile,
}

fn shortcut(component: &str, action: &str) -> Option<Shortcut> {
    if component != COMPONENT {
        return None;
    }
    match action {
        "toggle-remapping" => Some(Shortcut::ToggleRemapping),
        "next-profile" => Some(Shortcut::NextProfile),
        _ => None,
    }
}

fn action_id(action: &str, name: &str) -> Vec<String> {
    vec![
        COMPONENT.to_owned(),
        action.to_owned(),
        COMPONENT_NAME.to_owned(),
        name.to_owned(),
    ]
}

async fn call<B>(connection: &Connection, method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::DynamicType,
{
    connection
        .call_method(Some(SERVICE), PATH, Some(INTERFACE), method, body)
        .await
}

/// Make the actions known (names in `language`); `Ok(component object path)`.
async fn register(connection: &Connection, language: &str) -> zbus::Result<OwnedObjectPath> {
    for (action, key) in ACTIONS {
        let id = action_id(action, &tr_in(language, key));
        call(connection, "doRegister", &(&id,)).await?;
        let no_keys: Vec<(Vec<i32>,)> = Vec::new();
        call(connection, "setShortcutKeys", &(&id, no_keys, SET_PRESENT)).await?;
    }
    call(connection, "getComponent", &(COMPONENT,))
        .await?
        .body()
        .deserialize::<OwnedObjectPath>()
}

/// Register the shortcuts and run them on a thread of their own. `Err` (to log)
/// when kglobalaccel is not there (not KDE): then there are no global shortcuts.
pub fn start(connection: Connection, mailbox: Mailbox, language: &str) -> Result<(), String> {
    let component = zbus::block_on(register(&connection, language))
        .map_err(|e| format!("no global shortcuts ({e}): KDE's kglobalaccel is not running"))?;
    std::thread::spawn(move || zbus::block_on(listen(connection, mailbox, component)));
    Ok(())
}

async fn listen(connection: Connection, mailbox: Mailbox, component: OwnedObjectPath) {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(COMPONENT_INTERFACE)
        .member("globalShortcutPressed")
        .path(component)
        .build(); // zbus 6 builders report a bad name here, not per step
    let Ok(rule) = rule else {
        return;
    };
    let Ok(mut presses) = MessageStream::for_match_rule(rule, &connection, None).await else {
        return;
    };
    while let Some(Ok(message)) = presses.next().await {
        let Ok((component, action, _timestamp)) =
            message.body().deserialize::<(String, String, i64)>()
        else {
            continue;
        };
        let _ = match shortcut(&component, &action) {
            Some(Shortcut::ToggleRemapping) => mailbox.ask(Command::ToggleEnabled).await,
            Some(Shortcut::NextProfile) => mailbox.ask(Command::NextProfile).await,
            None => Ok(()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_of_our_actions_only_are_handled() {
        assert_eq!(
            shortcut("linmbc", "toggle-remapping"),
            Some(Shortcut::ToggleRemapping)
        );
        assert_eq!(
            shortcut("linmbc", "next-profile"),
            Some(Shortcut::NextProfile)
        );
        assert_eq!(shortcut("kwin", "next-profile"), None);
        assert_eq!(shortcut("linmbc", "other"), None);
    }

    #[test]
    fn every_action_is_handled_and_named_in_every_language() {
        for (action, key) in ACTIONS {
            assert!(shortcut(COMPONENT, action).is_some(), "{action}");
            for (language, _, _) in linmbc_core::i18n::LANGUAGES {
                assert_ne!(tr_in(language, key), key, "{language} {key}");
            }
        }
    }

    #[test]
    fn action_ids_follow_kglobalaccel_field_order() {
        // ComponentUnique, ActionUnique, ComponentFriendly, ActionFriendly
        assert_eq!(
            action_id("next-profile", "Next profile"),
            vec!["linmbc", "next-profile", "LinMBC", "Next profile"]
        );
    }
}
