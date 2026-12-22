// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Coefficients shared by running filters: [`CoefficientsPublisher`] and
//! [`CoefficientsSource`].

use std::fmt;
use std::sync::{Arc, Weak};

use syrp_rt::{Collector, HandoffReader, RtHandoff};

use crate::FilterError;

pub(crate) mod sealed {
    pub trait Sealed {}
}

/// A coefficient set that filters can share and a [`CoefficientsPublisher`] can swap. Sealed:
/// this crate's coefficient types implement it.
///
/// ```
/// use syrp_dsp_filters::{Coefficients, IirCoefficients};
/// let c = IirCoefficients::<f32>::default();
/// assert_eq!(c.state_size(), IirCoefficients::<f32>::MAX_ORDER);
/// ```
pub trait Coefficients: sealed::Sealed + Send + Sync + 'static {
    /// How many samples of memory per channel a filter reserves to run this set.
    /// [`IirCoefficients`](crate::IirCoefficients) always answer their maximum order, because
    /// an [`IirFilter`](crate::IirFilter) has room for every set.
    ///
    /// ```
    /// use syrp_dsp_filters::{Coefficients, IirCoefficients};
    /// let c = IirCoefficients::<f64>::make_first_order_low_pass(48_000.0, 100.0)?;
    /// assert_eq!(c.state_size(), 16);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    fn state_size(&self) -> usize;
}

/// How many swaps one source can make between two [`CoefficientsPublisher::collect`] calls.
const PENDING_DROPS: usize = 32;

/// Where a filter reads its coefficients from: a fixed set, or the live set of a
/// [`CoefficientsPublisher`].
///
/// Either way the set is behind an [`Arc`], so any number of filters share one allocation
/// (JUCE shares reference-counted coefficients the same way). Build a fixed source with
/// `From`; get a live one from [`CoefficientsPublisher::source`].
///
/// ```
/// use std::sync::Arc;
/// use syrp_dsp_filters::{BUTTERWORTH_Q, CoefficientsSource, IirCoefficients, IirFilter};
/// let shared = Arc::new(IirCoefficients::<f32>::make_low_pass(48_000.0, 500.0, BUTTERWORTH_Q)?);
/// let left = IirFilter::<f32>::new(Arc::clone(&shared));
/// let right = IirFilter::<f32>::new(CoefficientsSource::from(Arc::clone(&shared)));
/// assert_eq!(left.coefficients(), right.coefficients());
/// assert_eq!(Arc::strong_count(&shared), 3);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
pub struct CoefficientsSource<C>(Source<C>);

enum Source<C> {
    Fixed(Arc<C>),
    Live {
        reader: HandoffReader<Arc<C>>,
        max_state_size: usize,
        /// Tells the publisher that this source still exists.
        _alive: Arc<()>,
    },
}

impl<C: Coefficients> CoefficientsSource<C> {
    /// The coefficients this source holds now, without looking for newer ones. RT-safe.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let mut publisher = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// let source = publisher.source();
    /// assert_eq!(source.current(), &IirCoefficients::default());
    /// ```
    #[must_use]
    pub fn current(&self) -> &C {
        match &self.0 {
            Source::Fixed(c) => c,
            Source::Live { reader, .. } => reader.current(),
        }
    }

    /// The largest [`state_size`](Coefficients::state_size) this source will ever hold.
    /// Filters reserve this much memory, so that no swap has to allocate.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsSource, IirCoefficients};
    /// let source = CoefficientsSource::from(IirCoefficients::<f32>::default());
    /// assert_eq!(source.max_state_size(), 16);
    /// ```
    #[must_use]
    pub fn max_state_size(&self) -> usize {
        match &self.0 {
            Source::Fixed(c) => c.state_size(),
            Source::Live { max_state_size, .. } => *max_state_size,
        }
    }

    /// Switches to the most recently published coefficients, if there are newer ones, and
    /// returns them. RT-safe: it never locks, and the replaced set is freed later by
    /// [`CoefficientsPublisher::collect`]. A fixed source returns its fixed set.
    ///
    /// [`IirFilter`](crate::IirFilter) calls this at the start of every `process`. When a
    /// source is the state of a
    /// [`ProcessorDuplicator`](syrp_dsp_core::ProcessorDuplicator), call it on
    /// [`state_mut`](syrp_dsp_core::ProcessorDuplicator::state_mut) before `process`.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let mut publisher = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// let mut source = publisher.source();
    /// let next = IirCoefficients::make_first_order_low_pass(48_000.0, 100.0)?;
    /// publisher.publish(next)?;
    /// assert_eq!(source.latest(), &next);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn latest(&mut self) -> &C {
        match &mut self.0 {
            Source::Fixed(c) => c,
            Source::Live { reader, .. } => reader.latest(),
        }
    }
}

impl<C> From<Arc<C>> for CoefficientsSource<C> {
    fn from(coefficients: Arc<C>) -> Self {
        Self(Source::Fixed(coefficients))
    }
}

impl<C: fmt::Debug + Coefficients> fmt::Debug for CoefficientsSource<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoefficientsSource")
            .field("live", &matches!(self.0, Source::Live { .. }))
            .field("current", self.current())
            .finish()
    }
}

/// Publishes coefficients to filters that are running on an audio thread.
///
/// The publisher lives on the message thread (or any thread that may allocate). Each
/// [`source`](Self::source) it hands out goes into one filter, which picks up the latest
/// published set at its next `process` call: one atomic swap, no lock, no allocation and no
/// deallocation there. Sets the filters have let go of are freed by
/// [`collect`](Self::collect), which [`publish`](Self::publish) also runs.
///
/// Different sources may switch at different blocks. A filter whose publisher is gone keeps
/// its last coefficients.
///
/// ```
/// use syrp_dsp_filters::{BUTTERWORTH_Q, CoefficientsPublisher, IirCoefficients, IirFilter};
/// let design = |hz| IirCoefficients::<f32>::make_low_pass(48_000.0, hz, BUTTERWORTH_Q);
/// let mut publisher = CoefficientsPublisher::new(design(500.0)?);
/// let mut filter = IirFilter::<f32>::new(publisher.source()); // goes to the audio thread
/// publisher.publish(design(2_000.0)?)?;
/// assert_eq!(filter.coefficients(), &design(500.0)?);
/// filter.update_coefficients(); // `process` does this
/// assert_eq!(filter.coefficients(), &design(2_000.0)?);
/// # Ok::<(), syrp_dsp_filters::FilterError>(())
/// ```
pub struct CoefficientsPublisher<C> {
    current: Arc<C>,
    max_state_size: usize,
    writers: Vec<(RtHandoff<Arc<C>>, Weak<()>)>,
    collector: Collector,
}

impl<C: Coefficients> CoefficientsPublisher<C> {
    /// A publisher whose sources start with `initial`.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let p = CoefficientsPublisher::new(IirCoefficients::<f64>::default());
    /// assert_eq!(p.current().order(), 0);
    /// ```
    #[must_use]
    pub fn new(initial: C) -> Self {
        let size = initial.state_size();
        Self::with_max_state_size(initial, size)
    }

    /// A publisher that will also accept sets that need up to `max_state_size` samples of
    /// memory per channel ([`new`](Self::new) accepts none larger than `initial`).
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let mut p = CoefficientsPublisher::with_max_state_size(IirCoefficients::<f32>::default(), 64);
    /// assert_eq!(p.source().max_state_size(), 64);
    /// ```
    #[must_use]
    pub fn with_max_state_size(initial: C, max_state_size: usize) -> Self {
        Self {
            max_state_size: max_state_size.max(initial.state_size()),
            current: Arc::new(initial),
            writers: Vec::new(),
            collector: Collector::new(),
        }
    }

    /// A new source for one filter, holding the current set. Allocates.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients, IirFilter};
    /// let mut p = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// let filters = [IirFilter::<f32>::new(p.source()), IirFilter::new(p.source())];
    /// assert_eq!(filters[0].coefficients(), filters[1].coefficients());
    /// ```
    #[must_use]
    pub fn source(&mut self) -> CoefficientsSource<C> {
        let initial = Box::new(Arc::clone(&self.current));
        let (writer, reader) = RtHandoff::new(initial, self.collector.handle(PENDING_DROPS));
        let alive = Arc::new(());
        self.writers.push((writer, Arc::downgrade(&alive)));
        CoefficientsSource(Source::Live {
            reader,
            max_state_size: self.max_state_size,
            _alive: alive,
        })
    }

    /// Makes `coefficients` the current set for every source, then frees sets and
    /// forgets sources no longer in use. Allocates; call it off the audio thread.
    ///
    /// # Errors
    /// [`FilterError::StateTooLarge`] if the set needs more memory than the filters reserved.
    /// Nothing is published then. It cannot happen with [`IirCoefficients`](crate::IirCoefficients).
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let mut p = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// let mut source = p.source();
    /// let next = IirCoefficients::make_first_order_high_pass(44_100.0, 30.0)?;
    /// p.publish(next)?;
    /// assert_eq!((p.current(), source.latest()), (&next, &next));
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn publish(&mut self, coefficients: C) -> Result<(), FilterError> {
        let size = coefficients.state_size();
        if size > self.max_state_size {
            return Err(FilterError::StateTooLarge {
                size,
                max: self.max_state_size,
            });
        }
        self.current = Arc::new(coefficients);
        self.writers.retain(|(_, alive)| alive.strong_count() > 0);
        for (writer, _) in &self.writers {
            writer.publish(Box::new(Arc::clone(&self.current)));
        }
        self.collect();
        Ok(())
    }

    /// The most recently published set.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let p = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// assert_eq!(p.current(), &IirCoefficients::default());
    /// ```
    #[must_use]
    pub fn current(&self) -> &C {
        &self.current
    }

    /// Frees what the sources have replaced so far and returns how many swaps that covers.
    /// A source that makes 32 swaps without a collect keeps its set until the next one, so
    /// call this now and then (a UI timer will do) if nothing is published for a while.
    ///
    /// ```
    /// use syrp_dsp_filters::{CoefficientsPublisher, IirCoefficients};
    /// let mut p = CoefficientsPublisher::new(IirCoefficients::<f32>::default());
    /// let mut source = p.source();
    /// p.publish(IirCoefficients::default())?;
    /// source.latest();
    /// assert_eq!(p.collect(), 1);
    /// # Ok::<(), syrp_dsp_filters::FilterError>(())
    /// ```
    pub fn collect(&mut self) -> usize {
        self.collector.collect()
    }
}

impl<C: fmt::Debug> fmt::Debug for CoefficientsPublisher<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoefficientsPublisher")
            .field("current", &self.current)
            .field("sources", &self.writers.len())
            .finish_non_exhaustive()
    }
}
