// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Golden images: compares renders with stored PNG files, within a tolerance (feature `golden`).
//!
//! [`check`] is what a test calls. [`compare`] is the comparison alone, for renders from two
//! sources. Neither ever compares hashes, because processor families may round differently.

use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use syrp_error::{Diagnostic, ErrorCode};
use syrp_gfx_api::{RenderError, RenderTarget};

/// The variable that makes [`check`] write golden files instead of failing: set it to `1`.
/// ```
/// assert_eq!(syrp_render_cpu::golden::UPDATE_VARIABLE, "SYRP_UPDATE_GOLDENS");
/// ```
pub const UPDATE_VARIABLE: &str = "SYRP_UPDATE_GOLDENS";

/// How far a render may be from its golden.
///
/// A pixel differs when any of its premultiplied channels is more than `per_channel` away, and a
/// comparison passes while at most `max_ratio` of all pixels differ.
/// ```
/// use syrp_render_cpu::golden::Tolerance;
/// assert_eq!(Tolerance::GOLDEN, Tolerance::new(1, 0.005));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    per_channel: u8,
    max_ratio: f64,
}

impl Tolerance {
    /// Every byte is the same.
    /// ```
    /// use syrp_render_cpu::golden::Tolerance;
    /// assert_eq!(Tolerance::EXACT, Tolerance::new(0, 0.0));
    /// ```
    pub const EXACT: Self = Self::new(0, 0.0);

    /// For a deterministic render against its own golden: 1 step, 0.5% of the pixels.
    /// ```
    /// assert_eq!(syrp_render_cpu::golden::Tolerance::GOLDEN.per_channel(), 1);
    /// ```
    pub const GOLDEN: Self = Self::new(1, 0.005);

    /// For the same scene from another rasteriser: 32 steps, 2% of the pixels.
    /// ```
    /// assert_eq!(syrp_render_cpu::golden::Tolerance::CROSS_RENDERER.per_channel(), 32);
    /// ```
    pub const CROSS_RENDERER: Self = Self::new(32, 0.02);

    /// A tolerance. A `max_ratio` that is negative or NaN lets no pixel differ.
    /// ```
    /// let loose = syrp_render_cpu::golden::Tolerance::new(3, 0.1);
    /// assert_eq!(loose.max_ratio(), 0.1);
    /// ```
    pub const fn new(per_channel: u8, max_ratio: f64) -> Self {
        Self {
            per_channel,
            max_ratio: if max_ratio > 0.0 { max_ratio } else { 0.0 },
        }
    }

    /// The largest channel difference that still counts as equal.
    /// ```
    /// assert_eq!(syrp_render_cpu::golden::Tolerance::new(3, 0.1).per_channel(), 3);
    /// ```
    pub const fn per_channel(self) -> u8 {
        self.per_channel
    }

    /// The largest part of the pixels that may differ.
    /// ```
    /// assert_eq!(syrp_render_cpu::golden::Tolerance::new(3, -1.0).max_ratio(), 0.0);
    /// ```
    pub const fn max_ratio(self) -> f64 {
        self.max_ratio
    }
}

/// What [`compare`] found.
/// ```
/// use syrp_gfx_api::{RenderError, RenderTarget};
/// use syrp_render_cpu::golden::{Tolerance, compare};
/// let clear = RenderTarget::with_pixels(4, 1, 1.0)?;
/// let mut dot = clear.clone();
/// dot.pixels_mut().unwrap()[..4].copy_from_slice(&[9, 0, 0, 9]);
/// let report = compare(&dot, &clear, Tolerance::new(1, 0.25))?;
/// assert_eq!((report.differing_pixels(), report.max_delta()), (1, 9));
/// assert!(report.passed());
/// # Ok::<(), RenderError>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    differing: u64,
    total: u64,
    max_delta: u8,
    tolerance: Tolerance,
    diff: RenderTarget,
}

impl Report {
    /// How many pixels differ by more than the tolerance allows.
    /// ```
    /// # use syrp_render_cpu::golden::{Tolerance, compare};
    /// # let t = syrp_gfx_api::RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    /// assert_eq!(compare(&t, &t, Tolerance::EXACT)?.differing_pixels(), 0);
    /// # Ok::<(), syrp_gfx_api::RenderError>(())
    /// ```
    pub fn differing_pixels(&self) -> u64 {
        self.differing
    }

    /// The part of the pixels that differ, from 0 to 1.
    /// ```
    /// # use syrp_render_cpu::golden::{Tolerance, compare};
    /// # let t = syrp_gfx_api::RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    /// assert_eq!(compare(&t, &t, Tolerance::EXACT)?.ratio(), 0.0);
    /// # Ok::<(), syrp_gfx_api::RenderError>(())
    /// ```
    pub fn ratio(&self) -> f64 {
        match self.total {
            0 => 0.0,
            total => self.differing as f64 / total as f64,
        }
    }

    /// The largest difference in any channel, tolerated ones included.
    /// ```
    /// # use syrp_render_cpu::golden::{Tolerance, compare};
    /// # let t = syrp_gfx_api::RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    /// assert_eq!(compare(&t, &t, Tolerance::EXACT)?.max_delta(), 0);
    /// # Ok::<(), syrp_gfx_api::RenderError>(())
    /// ```
    pub fn max_delta(&self) -> u8 {
        self.max_delta
    }

    /// Whether the render is within the tolerance.
    /// ```
    /// # use syrp_render_cpu::golden::{Tolerance, compare};
    /// # let t = syrp_gfx_api::RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    /// assert!(compare(&t, &t, Tolerance::EXACT)?.passed());
    /// # Ok::<(), syrp_gfx_api::RenderError>(())
    /// ```
    pub fn passed(&self) -> bool {
        self.ratio() <= self.tolerance.max_ratio
    }

    /// A picture of the differences: a pale grey copy of the golden, with every differing pixel
    /// in red, stronger for a larger difference.
    /// ```
    /// # use syrp_render_cpu::golden::{Tolerance, compare};
    /// # let t = syrp_gfx_api::RenderTarget::with_pixels(2, 2, 1.0).unwrap();
    /// assert_eq!(compare(&t, &t, Tolerance::EXACT)?.diff().width(), 2);
    /// # Ok::<(), syrp_gfx_api::RenderError>(())
    /// ```
    pub fn diff(&self) -> &RenderTarget {
        &self.diff
    }
}

/// Compares a render with a golden. Images of different sizes differ in every pixel.
///
/// # Errors
/// [`RenderError::InvalidTarget`] when either has no pixels to read.
/// ```
/// use syrp_gfx_api::{RenderError, RenderTarget};
/// use syrp_render_cpu::golden::{Tolerance, compare};
/// let (small, large) = (RenderTarget::with_pixels(1, 1, 1.0)?, RenderTarget::with_pixels(2, 1, 1.0)?);
/// assert!(!compare(&small, &large, Tolerance::GOLDEN)?.passed());
/// # Ok::<(), RenderError>(())
/// ```
pub fn compare(
    actual: &RenderTarget,
    golden: &RenderTarget,
    tolerance: Tolerance,
) -> Result<Report, RenderError> {
    let missing = || RenderError::InvalidTarget;
    let got = actual.pixels().ok_or_else(missing)?;
    let want = golden.pixels().ok_or_else(missing)?;
    let same_size = (actual.width(), actual.height()) == (golden.width(), golden.height());
    let mut diff = RenderTarget::with_pixels(golden.width(), golden.height(), 1.0)?;
    let (mut differing, mut max_delta) = (0, 0);
    let out = diff.pixels_mut().ok_or_else(missing)?;
    for (i, (out, want)) in out
        .chunks_exact_mut(4)
        .zip(want.chunks_exact(4))
        .enumerate()
    {
        let delta = match same_size {
            true => {
                let got = &got[i * 4..i * 4 + 4];
                let deltas = got.iter().zip(want).map(|(g, w)| g.abs_diff(*w));
                deltas.max().unwrap_or(0)
            }
            false => u8::MAX,
        };
        max_delta = max_delta.max(delta);
        out.copy_from_slice(&if delta > tolerance.per_channel {
            differing += 1;
            [128 + delta / 2, 0, 0, 255]
        } else {
            // On white, so that transparent parts of the golden are light.
            let mean = want[..3].iter().map(|&c| u16::from(c)).sum::<u16>() / 3;
            let on_white = (mean + 255 - u16::from(want[3])).min(255);
            let grey = (191 + on_white / 4) as u8;
            [grey, grey, grey, 255]
        });
    }
    let mut total = u64::from(golden.width()) * u64::from(golden.height());
    if !same_size {
        // Also when the golden is the empty one.
        total = total.max(1);
        (differing, max_delta) = (total, u8::MAX);
    }
    Ok(Report {
        differing,
        total,
        max_delta,
        tolerance,
        diff,
    })
}

/// Why [`check`] failed.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_render_cpu::golden::{Tolerance, check};
/// let render = syrp_gfx_api::RenderTarget::with_pixels(1, 1, 1.0).unwrap();
/// let missing = check(&render, "no/such/golden.png", Tolerance::GOLDEN, "target/diffs");
/// # if std::env::var_os("SYRP_UPDATE_GOLDENS").is_none() {
/// assert_eq!(missing.unwrap_err().code().as_str(), "SYRP-GFX-0205");
/// # }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum GoldenError {
    /// The render is not within the tolerance of the golden (`SYRP-GFX-0204`).
    #[non_exhaustive]
    Mismatch {
        /// The golden file.
        golden: PathBuf,
        /// Where the picture of the differences was written. The render is beside it, with
        /// `actual` in place of `diff`.
        diff: PathBuf,
        /// What the comparison found.
        report: Box<Report>,
    },
    /// A golden or diff file could not be read or written (`SYRP-GFX-0205`).
    #[non_exhaustive]
    File {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        reason: String,
    },
    /// One of the images has no pixels to read.
    #[non_exhaustive]
    Render(RenderError),
}

impl fmt::Display for GoldenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Test runners print only this text, so it carries the code.
        match self {
            Self::Mismatch {
                golden,
                diff,
                report,
            } => write!(
                f,
                "SYRP-GFX-0204: the render does not match {}: {} pixels ({:.2}%) differ, by up to \
                 {}; see {}",
                golden.display(),
                report.differing,
                report.ratio() * 100.0,
                report.max_delta,
                diff.display()
            ),
            Self::File { path, reason } => {
                write!(f, "SYRP-GFX-0205: {}: {reason}", path.display())
            }
            Self::Render(error) => error.fmt(f),
        }
    }
}

impl Error for GoldenError {}

impl Diagnostic for GoldenError {
    fn code(&self) -> ErrorCode {
        match self {
            Self::Mismatch { .. } => ErrorCode::new("SYRP-GFX-0204"),
            Self::File { .. } => ErrorCode::new("SYRP-GFX-0205"),
            Self::Render(error) => error.code(),
        }
    }
}

impl From<RenderError> for GoldenError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

/// Checks a render against the golden PNG file `golden`.
///
/// When it does not match, a picture of the differences and the render itself are written to
/// `diff_dir`, as `<name>.diff.png` and `<name>.actual.png`. With the environment variable
/// [`SYRP_UPDATE_GOLDENS`](UPDATE_VARIABLE) set to `1` the golden is written instead, unless it
/// already has exactly these pixels.
///
/// # Errors
/// - [`GoldenError::Mismatch`] when the render is not within the tolerance;
/// - [`GoldenError::File`] when the golden is missing or not a PNG, or a file cannot be written;
/// - [`GoldenError::Render`] when the render has no pixels to read.
/// ```no_run
/// use syrp_render_cpu::golden::{Tolerance, check};
/// # let render = syrp_gfx_api::RenderTarget::with_pixels(1, 1, 1.0).unwrap();
/// check(&render, "tests/goldens/button.png", Tolerance::GOLDEN, "target/diffs")?;
/// # Ok::<(), syrp_render_cpu::golden::GoldenError>(())
/// ```
pub fn check(
    render: &RenderTarget,
    golden: impl AsRef<Path>,
    tolerance: Tolerance,
    diff_dir: impl AsRef<Path>,
) -> Result<(), GoldenError> {
    let update = std::env::var(UPDATE_VARIABLE).is_ok_and(|v| v == "1");
    check_or_update(
        render,
        golden.as_ref(),
        tolerance,
        diff_dir.as_ref(),
        update,
    )
}

fn check_or_update(
    render: &RenderTarget,
    golden: &Path,
    tolerance: Tolerance,
    diff_dir: &Path,
    update: bool,
) -> Result<(), GoldenError> {
    let stored = read_png(golden);
    if update {
        let same =
            |g: &RenderTarget| compare(render, g, Tolerance::EXACT).is_ok_and(|r| r.passed());
        return match stored.is_ok_and(|g| same(&g)) {
            true => Ok(()),
            false => write_png(golden, render),
        };
    }
    let report = compare(render, &stored?, tolerance)?;
    if report.passed() {
        return Ok(());
    }
    let name = golden.file_stem().unwrap_or_default().to_string_lossy();
    let diff = diff_dir.join(format!("{name}.diff.png"));
    write_png(&diff, &report.diff)?;
    write_png(&diff_dir.join(format!("{name}.actual.png")), render)?;
    Err(GoldenError::Mismatch {
        golden: golden.to_owned(),
        diff,
        report: Box::new(report),
    })
}

fn file_error(path: &Path, reason: impl ToString) -> GoldenError {
    GoldenError::File {
        path: path.to_owned(),
        reason: reason.to_string(),
    }
}

fn read_png(path: &Path) -> Result<RenderTarget, GoldenError> {
    let bytes = fs::read(path).map_err(|e| file_error(path, e))?;
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .map_err(|e| file_error(path, e))?;
    let (kind, depth) = reader.output_color_type();
    if (kind, depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return Err(file_error(path, "a golden has to be an 8-bit RGBA image"));
    }
    let (w, h) = (reader.info().width, reader.info().height);
    let mut target = RenderTarget::with_pixels(w, h, 1.0)?;
    let pixels = target.pixels_mut().unwrap_or_default();
    reader.next_frame(pixels).map_err(|e| file_error(path, e))?;
    for p in pixels.chunks_exact_mut(4) {
        let a = u16::from(p[3]);
        p[..3]
            .iter_mut()
            .for_each(|c| *c = ((u16::from(*c) * a + 127) / 255) as u8);
    }
    Ok(target)
}

/// Writes straight alpha, as PNG has it. That loses nothing: rounding to the nearest step and
/// multiplying by the alpha again gives the premultiplied value back.
fn write_png(path: &Path, image: &RenderTarget) -> Result<(), GoldenError> {
    let premultiplied = image.pixels().ok_or(RenderError::InvalidTarget)?;
    let mut straight = premultiplied.to_vec();
    for p in straight.chunks_exact_mut(4) {
        let a = u16::from(p[3]).max(1);
        p[..3]
            .iter_mut()
            .for_each(|c| *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8);
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(&straight));
    written.map_err(|e| file_error(path, e))?;
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, &bytes))
        .map_err(|e| file_error(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty directory for one test.
    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("syrp-golden-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn target(width: u32, pixels: &[[u8; 4]]) -> RenderTarget {
        let mut t = RenderTarget::with_pixels(width, pixels.len() as u32 / width, 1.0).unwrap();
        t.pixels_mut()
            .unwrap()
            .copy_from_slice(pixels.as_flattened());
        t
    }

    #[test]
    fn b6_every_premultiplied_pixel_survives_a_golden_file() {
        let pixels: Vec<_> = (0..=255u8)
            .flat_map(|a| (0..=255u8).map(move |c| [c.min(a), 0, a, a]))
            .collect();
        let (dir, all) = (directory("roundtrip"), target(256, &pixels));
        let file = dir.join("all.png");
        write_png(&file, &all).unwrap();
        assert!(read_png(&file).unwrap().pixels() == all.pixels());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn b6_a_mismatch_writes_a_diff_and_only_an_update_writes_the_golden() {
        let dir = directory("mismatch");
        let (golden, diffs) = (dir.join("goldens/a.png"), dir.join("diffs"));
        let (old, new) = (target(2, &[[9; 4], [0; 4]]), target(2, &[[9; 4], [2; 4]]));
        let run = |t: &RenderTarget, update| {
            check_or_update(t, &golden, Tolerance::GOLDEN, &diffs, update)
        };
        let missing = run(&old, false).unwrap_err();
        assert_eq!(missing.code().as_str(), "SYRP-GFX-0205");
        assert!(!golden.exists());
        run(&old, true).unwrap();
        run(&old, false).unwrap();
        assert!(!diffs.exists());

        let before = fs::read(&golden).unwrap();
        let error = run(&new, false).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-GFX-0204");
        assert!(error.to_string().contains("SYRP-GFX-0204"), "{error}");
        assert_eq!(fs::read(&golden).unwrap(), before);
        let diff = read_png(&diffs.join("a.diff.png")).unwrap();
        assert_eq!(diff.pixels().unwrap()[4..], [129, 0, 0, 255]);
        let actual = read_png(&diffs.join("a.actual.png")).unwrap();
        assert_eq!(actual.pixels(), new.pixels());

        run(&new, true).unwrap();
        run(&new, false).unwrap();
        fs::write(&golden, b"not a png").unwrap();
        assert_eq!(
            run(&new, false).unwrap_err().code().as_str(),
            "SYRP-GFX-0205"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn b6_the_tolerance_counts_pixels_beyond_the_channel_limit() {
        let golden = target(200, &[[100; 4]; 400]);
        let mut render = golden.clone();
        let pixels = render.pixels_mut().unwrap();
        pixels.iter_mut().for_each(|c| *c += 1);
        pixels[..8].fill(140);
        let report = compare(&render, &golden, Tolerance::GOLDEN).unwrap();
        assert_eq!((report.differing_pixels(), report.max_delta()), (2, 40));
        assert!(report.passed());
        render.pixels_mut().unwrap()[8] = 98;
        let report = compare(&render, &golden, Tolerance::GOLDEN).unwrap();
        assert!(!report.passed() && report.differing_pixels() == 3);
    }

    #[test]
    fn b6_other_sizes_never_match() {
        let (empty, one) = (target(1, &[]), target(1, &[[0; 4]]));
        let loose = Tolerance::new(255, 0.5);
        for (a, b) in [(&empty, &one), (&one, &empty)] {
            assert!(!compare(a, b, loose).unwrap().passed());
        }
        assert!(compare(&empty, &empty, Tolerance::EXACT).unwrap().passed());
    }
}
