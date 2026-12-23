//! The user's display options on Windows: "Animation effects" and "Transparency effects".
use std::sync::OnceLock;

use ::windows::{Foundation::TypedEventHandler, UI::ViewManagement::UISettings, core::Result};

use crate::shell::UserEvent;

/// Whether "Transparency effects" is off (Settings > Personalization > Colors).
pub(crate) fn reduce_transparency() -> bool {
    is_off(UISettings::AdvancedEffectsEnabled)
}

/// Whether "Animation effects" is off (Settings > Accessibility > Visual effects).
pub(crate) fn reduce_motion() -> bool {
    is_off(UISettings::AnimationsEnabled)
}

/// An option that cannot be read counts as on, which is how Windows ships.
fn is_off(option: fn(&UISettings) -> Result<bool>) -> bool {
    // Kept for the life of the process, since apps ask on every frame. It always gives the current values.
    static SETTINGS: OnceLock<Option<UISettings>> = OnceLock::new();
    SETTINGS
        .get_or_init(|| UISettings::new().ok())
        .as_ref()
        .is_some_and(|s| !option(s).unwrap_or(true))
}

/// Subscriptions to changes of the options; dropping it unsubscribes.
pub(crate) struct SystemEvents {
    settings: Option<UISettings>,
    transparency: Option<i64>,
    animations: Option<i64>,
}

impl SystemEvents {
    /// Reports a changed option to `notify`, from a thread of the system's. An option this version of
    /// Windows does not report is still read correctly whenever the app asks.
    pub fn install(notify: impl Fn(UserEvent) + Clone + Send + 'static) -> SystemEvents {
        let settings = UISettings::new().ok();
        let transparency = settings.as_ref().and_then(|s| {
            let notify = notify.clone();
            s.AdvancedEffectsEnabledChanged(&TypedEventHandler::new(move |_, _| {
                notify(UserEvent::DisplayOptionsChanged);
                Ok(())
            }))
            .ok()
        });
        let animations = settings.as_ref().and_then(|s| {
            s.AnimationsEnabledChanged(&TypedEventHandler::new(move |_, _| {
                notify(UserEvent::DisplayOptionsChanged);
                Ok(())
            }))
            .ok()
        });
        SystemEvents {
            settings,
            transparency,
            animations,
        }
    }
}

impl Drop for SystemEvents {
    fn drop(&mut self) {
        let Some(settings) = &self.settings else {
            return;
        };
        if let Some(token) = self.transparency {
            let _ = settings.RemoveAdvancedEffectsEnabledChanged(token);
        }
        if let Some(token) = self.animations {
            let _ = settings.RemoveAnimationsEnabledChanged(token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_option_that_cannot_be_read_does_not_reduce_anything() {
        assert!(!is_off(|_| Err(::windows::core::Error::empty())));
        assert!(!is_off(|_| Ok(true)));
        assert!(is_off(|_| Ok(false)));
    }
}
