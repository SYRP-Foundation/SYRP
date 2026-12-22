//! Telling the application about added, removed and default devices.

use std::sync::{Arc, Mutex, PoisonError};

use syrp_device_api::{DeviceChange, DeviceChangeNotifier, DeviceId};

use crate::device_type::{default_device, list};
use crate::hal::{Event, Hal, HalResult, SYSTEM_OBJECT, Subscription};

/// What the application has been told so far.
struct Known {
    notifier: DeviceChangeNotifier,
    devices: Vec<DeviceId>,
    default: Option<DeviceId>,
}

impl Known {
    fn new(hal: &dyn Hal, notifier: DeviceChangeNotifier) -> HalResult<Self> {
        Ok(Known {
            notifier,
            devices: ids(hal)?,
            default: default_device(hal).unwrap_or(None),
        })
    }

    /// Reports how the system differs from what is known: removed devices, then added ones,
    /// then the default. A list that cannot be read now is left for the next notification.
    fn refresh(&mut self, hal: &dyn Hal) {
        if let Ok(now) = ids(hal) {
            for id in self.devices.iter().filter(|id| !now.contains(id)) {
                self.notifier.notify(DeviceChange::Removed(id.clone()));
            }
            for id in now.iter().filter(|id| !self.devices.contains(id)) {
                self.notifier.notify(DeviceChange::Added(id.clone()));
            }
            self.devices = now;
        }
        if let Ok(default) = default_device(hal)
            && default != self.default
        {
            self.notifier.notify(DeviceChange::DefaultChanged);
            self.default = default;
        }
    }
}

fn ids(hal: &dyn Hal) -> HalResult<Vec<DeviceId>> {
    Ok(list(hal)?.iter().map(|i| i.id().clone()).collect())
}

/// Notifies until dropped.
pub(crate) struct Watch {
    /// `None` once stopped, for a listener call that is still under way.
    known: Arc<Mutex<Option<Known>>>,
    _listening: [Subscription; 2],
}

impl Watch {
    pub(crate) fn new(hal: &Arc<dyn Hal>, notifier: DeviceChangeNotifier) -> HalResult<Self> {
        let known = Arc::new(Mutex::new(None::<Known>));
        let listen = |event| {
            let (known, hal_then) = (Arc::clone(&known), Arc::clone(hal));
            let refresh = move || {
                let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(known) = known.as_mut() {
                    known.refresh(&*hal_then);
                }
            };
            hal.listen(SYSTEM_OBJECT, event, Arc::new(refresh))
        };
        // Listening starts before the first look, so no change falls in between.
        let listening = [listen(Event::DeviceList)?, listen(Event::DefaultOutput)?];
        let mut first = known.lock().unwrap_or_else(PoisonError::into_inner);
        *first = Some(Known::new(&**hal, notifier)?);
        drop(first);
        Ok(Watch {
            known,
            _listening: listening,
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        *self.known.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}
