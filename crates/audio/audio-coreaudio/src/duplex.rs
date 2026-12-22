//! Private aggregate devices, which run an input and an output device as one.

use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::caps::{Sides, total_channels};
use crate::hal::{Aggregate, Direction, Event, Hal, ObjectId, Subscription};
use crate::{CoreAudioError, negotiate};

/// Starts the UID of every aggregate made here, so that `devices()` can leave them out: a
/// private aggregate is hidden from other processes, not from the one that made it.
const UID_PREFIX: &str = "dev.syrp.duplex.";

pub(crate) fn is_ours(uid: &str) -> bool {
    uid.starts_with(UID_PREFIX)
}

/// An aggregate device that exists until dropped.
pub(crate) struct Duplex {
    pub(crate) object: ObjectId,
    /// The aggregate's channel that is channel 0 of the input device. The output device comes
    /// first in the aggregate, so its own inputs, if any, precede it.
    pub(crate) first_input: u32,
    _exists: Subscription,
}

impl Duplex {
    /// Combines two devices: the output one is the clock, the input one is drift-corrected.
    /// Waits until the aggregate has the channels of both.
    pub(crate) fn new(
        hal: &Arc<dyn Hal>,
        sides: Sides,
        (input, output): (&str, &str),
        timeout: Duration,
    ) -> Result<Self, CoreAudioError> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        let object = hal.create_aggregate(&Aggregate {
            uid: format!("{UID_PREFIX}{}.{number}", process::id()),
            name: format!("Syrp duplex {number}"),
            output: output.to_owned(),
            input: input.to_owned(),
        })?;
        let owner = Arc::clone(hal);
        let exists = Subscription::new(move || {
            // Failure means that it has gone already.
            let _ = owner.destroy_aggregate(object);
        });
        let count = |device, side| total_channels(&**hal, device, side);
        let first_input = count(sides.output, Direction::Input)?;
        let inputs = first_input.saturating_add(count(sides.input, Direction::Input)?);
        let outputs = count(sides.output, Direction::Output)?;
        negotiate::confirm(
            &**hal,
            (object, Event::Streams, "aggregate device"),
            timeout,
            // The HAL builds the aggregate in the background, so reading it may fail at first.
            || {
                let ready = |side, needed| count(object, side).is_ok_and(|n| n >= needed);
                Ok(ready(Direction::Input, inputs) && ready(Direction::Output, outputs))
            },
            || Ok(()),
        )?;
        Ok(Duplex {
            object,
            first_input,
            _exists: exists,
        })
    }
}
