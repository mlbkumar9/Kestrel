//! View model of the per-frame graph on the Metrics page: which metric and files it shows, the
//! zoomed frame range, and the reduction of long clips to what a plot that wide can draw.

use std::collections::BTreeSet;

use kestrel_core::metrics::{FileMetrics, FrameRow, MetricsOutcome};

/// Files the graph draws, one colour each. The table and the CSVs cover every file.
pub const MAX_SERIES: usize = 8;
/// Narrowest zoom, in frames.
const MIN_SPAN: f64 = 10.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GraphMetric {
    #[default]
    Vmaf,
    Psnr,
    Ssim,
    Xpsnr,
}

impl GraphMetric {
    pub const ALL: [Self; 4] = [Self::Vmaf, Self::Psnr, Self::Ssim, Self::Xpsnr];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vmaf => "VMAF",
            Self::Psnr => "PSNR",
            Self::Ssim => "SSIM",
            Self::Xpsnr => "XPSNR",
        }
    }

    /// What the value axis measures.
    pub fn axis(self) -> &'static str {
        match self {
            Self::Vmaf => "VMAF score",
            Self::Psnr => "PSNR (dB)",
            Self::Ssim => "SSIM",
            Self::Xpsnr => "XPSNR (dB)",
        }
    }

    pub fn of(self, row: &FrameRow) -> Option<f64> {
        match self {
            Self::Vmaf => row.vmaf,
            Self::Psnr => row.psnr,
            Self::Ssim => row.ssim,
            Self::Xpsnr => row.xpsnr,
        }
    }

    pub fn mean(self, file: &FileMetrics) -> Option<f64> {
        let summary = &file.summary;
        match self {
            Self::Vmaf => summary.vmaf.as_ref().map(|stats| stats.mean),
            Self::Psnr => summary.psnr.as_ref().map(|stats| stats.mean),
            Self::Ssim => summary.ssim.as_ref().map(|stats| stats.mean),
            Self::Xpsnr => summary.xpsnr.as_ref().map(|stats| stats.mean),
        }
    }

    /// Highest value the metric can take, so the axis never runs past it.
    fn ceiling(self) -> f64 {
        match self {
            Self::Vmaf => 100.0,
            Self::Ssim => 1.0,
            Self::Psnr | Self::Xpsnr => f64::INFINITY,
        }
    }

    /// Smallest height of the value axis, so a flat curve is not blown up into noise.
    fn min_height(self) -> f64 {
        match self {
            Self::Ssim => 0.002,
            _ => 1.0,
        }
    }

    pub fn format(self, value: f64) -> String {
        match self {
            Self::Ssim => format!("{value:.4}"),
            _ => format!("{value:.2}"),
        }
    }
}

/// Metrics at least one file of the run has scores for.
pub fn available(outcome: &MetricsOutcome) -> Vec<GraphMetric> {
    GraphMetric::ALL
        .into_iter()
        .filter(|metric| {
            outcome
                .files
                .iter()
                .filter_map(|file| file.outcome.as_ref().ok())
                .any(|file| metric.mean(file).is_some())
        })
        .collect()
}

/// A drag in progress: where it started and the frame range shown then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pan {
    from: f64,
    view: (f64, f64),
}

#[derive(Clone, Debug, Default)]
pub struct GraphState {
    metric: GraphMetric,
    /// Files switched off in the legend, by position in the run.
    hidden: BTreeSet<usize>,
    /// Shown frame range; `None` is the whole clip.
    view: Option<(f64, f64)>,
    /// Frame under the pointer.
    pub cursor: Option<usize>,
    pan: Option<Pan>,
}

impl GraphState {
    /// Forgets everything that belonged to the previous run; the metric choice stays.
    pub fn reset(&mut self) {
        *self = Self {
            metric: self.metric,
            ..Self::default()
        };
    }

    pub fn set_metric(&mut self, metric: GraphMetric) {
        self.metric = metric;
    }

    /// The chosen metric, or the first measured one when the run left the chosen one out.
    pub fn metric(&self, available: &[GraphMetric]) -> Option<GraphMetric> {
        available
            .contains(&self.metric)
            .then_some(self.metric)
            .or_else(|| available.first().copied())
    }

    pub fn is_shown(&self, file: usize) -> bool {
        file < MAX_SERIES && !self.hidden.contains(&file)
    }

    pub fn toggle(&mut self, file: usize) {
        if !self.hidden.remove(&file) {
            self.hidden.insert(file);
        }
    }

    pub fn is_zoomed(&self) -> bool {
        self.view.is_some()
    }

    /// Shown frame range of a clip whose last frame is `last`.
    pub fn view(&self, last: usize) -> (f64, f64) {
        self.view.unwrap_or((0.0, full(last)))
    }

    /// Shrinks (`factor` < 1) or widens the range around the point `anchor` (0..=1 across it).
    pub fn zoom(&mut self, last: usize, anchor: f64, factor: f64) {
        let (start, end) = self.view(last);
        let anchor = anchor.clamp(0.0, 1.0);
        let fixed = start + (end - start) * anchor;
        let span = ((end - start) * factor).clamp(MIN_SPAN.min(full(last)), full(last));
        self.set_view(last, fixed - span * anchor, span);
    }

    pub fn reset_zoom(&mut self) {
        self.view = None;
        self.pan = None;
    }

    pub fn start_pan(&mut self, last: usize, at: f64) {
        self.pan = Some(Pan {
            from: at,
            view: self.view(last),
        });
    }

    /// Moves the range with the pointer. Returns false when no drag is in progress.
    pub fn pan_to(&mut self, last: usize, at: f64) -> bool {
        let Some(Pan { from, view }) = self.pan else {
            return false;
        };
        let span = view.1 - view.0;
        self.set_view(last, view.0 - (at - from) * span, span);
        true
    }

    /// Returns whether a drag was in progress.
    pub fn end_pan(&mut self) -> bool {
        self.pan.take().is_some()
    }

    fn set_view(&mut self, last: usize, start: f64, span: f64) {
        let full = full(last);
        if span >= full {
            self.view = None;
        } else {
            let start = start.clamp(0.0, full - span);
            self.view = Some((start, start + span));
        }
    }
}

/// Width of the whole clip in frames; a single-frame clip still gets an axis.
fn full(last: usize) -> f64 {
    last.max(1) as f64
}

/// Last frame number over every measured file.
pub fn last_frame(outcome: &MetricsOutcome) -> usize {
    outcome
        .files
        .iter()
        .filter_map(|file| file.outcome.as_ref().ok()?.rows.last())
        .map(|row| row.frame)
        .max()
        .unwrap_or(0)
}

/// The score at `frame`.
pub fn value_at(rows: &[FrameRow], metric: GraphMetric, frame: usize) -> Option<f64> {
    let index = rows.binary_search_by_key(&frame, |row| row.frame).ok()?;
    metric.of(&rows[index])
}

/// A (frame, score) point of a curve.
pub type Sample = (f64, f64);

/// Lowest and highest point of one plot column.
struct Column {
    index: i64,
    low: Sample,
    high: Sample,
}

impl Column {
    /// Adds the two extremes to `run` in frame order.
    fn finish(self, run: &mut Vec<Sample>) {
        let (first, second) = if self.low.0 <= self.high.0 {
            (self.low, self.high)
        } else {
            (self.high, self.low)
        };
        run.push(first);
        if first != second {
            run.push(second);
        }
    }
}

/// Connected runs of points for the frames in `view`, plus one neighbour on each side so lines
/// reach the plot edges. When there are more than two frames per column, each column keeps its
/// lowest and highest score, so a single bad frame stays visible at any zoom. A frame without a
/// score breaks the line.
pub fn curve(
    rows: &[FrameRow],
    metric: GraphMetric,
    view: (f64, f64),
    columns: usize,
) -> Vec<Vec<Sample>> {
    let first = rows.partition_point(|row| (row.frame as f64) < view.0);
    let end = rows.partition_point(|row| (row.frame as f64) <= view.1);
    let shown = &rows[first.saturating_sub(1)..(end + 1).min(rows.len())];
    let columns = columns.max(1);
    let frames_per_column = (view.1 - view.0).max(1.0) / columns as f64;
    let reduce = shown.len() > columns * 2;
    let mut runs = Vec::new();
    let mut run: Vec<Sample> = Vec::new();
    let mut column: Option<Column> = None;
    for row in shown {
        let Some(value) = metric.of(row) else {
            if let Some(column) = column.take() {
                column.finish(&mut run);
            }
            if !run.is_empty() {
                runs.push(std::mem::take(&mut run));
            }
            continue;
        };
        let sample = (row.frame as f64, value);
        if !reduce {
            run.push(sample);
            continue;
        }
        let index = ((sample.0 - view.0) / frames_per_column).floor() as i64;
        match &mut column {
            Some(column) if column.index == index => {
                if value < column.low.1 {
                    column.low = sample;
                }
                if value > column.high.1 {
                    column.high = sample;
                }
            }
            _ => {
                let next = Column {
                    index,
                    low: sample,
                    high: sample,
                };
                if let Some(done) = column.replace(next) {
                    done.finish(&mut run);
                }
            }
        }
    }
    if let Some(column) = column {
        column.finish(&mut run);
    }
    if !run.is_empty() {
        runs.push(run);
    }
    runs
}

/// Bottom and top of the value axis for the scores in view, with a little air.
pub fn value_range(metric: GraphMetric, values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    let (low, high) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
        (low.min(value), high.max(value))
    });
    if !low.is_finite() || !high.is_finite() {
        return None;
    }
    let air = (high - low).max(metric.min_height()) * 0.08;
    let top = (high + air).min(metric.ceiling().max(high));
    let mut bottom = (low - air).min(top - metric.min_height());
    // Only SSIM goes below zero; every other axis stops there.
    if low >= 0.0 {
        bottom = bottom.max(0.0);
    }
    Some((bottom, top.max(bottom + metric.min_height())))
}

/// Round axis values inside `low..=high`, about `count` of them, and the decimals they need.
pub fn ticks(low: f64, high: f64, count: usize) -> (Vec<f64>, usize) {
    let span = high - low;
    if !span.is_finite() || span <= 0.0 {
        return (Vec::new(), 0);
    }
    let raw = span / count.max(1) as f64;
    let unit = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0]
        .into_iter()
        .map(|factor| factor * unit)
        .find(|step| *step >= raw * 0.999)
        .unwrap_or(unit * 10.0);
    let decimals = (-(step.log10() + 1e-9).floor()).max(0.0) as usize;
    let first = (low / step - 1e-9).ceil() as i64;
    let last = (high / step + 1e-9).floor() as i64;
    (
        (first..=last).map(|index| index as f64 * step).collect(),
        decimals,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(scores: impl IntoIterator<Item = Option<f64>>) -> Vec<FrameRow> {
        scores
            .into_iter()
            .enumerate()
            .map(|(frame, vmaf)| FrameRow {
                frame,
                vmaf,
                ..FrameRow::default()
            })
            .collect()
    }

    fn assert_view(graph: &GraphState, last: usize, expected: (f64, f64)) {
        let view = graph.view(last);
        assert!(
            (view.0 - expected.0).abs() < 1e-9 && (view.1 - expected.1).abs() < 1e-9,
            "{view:?} is not {expected:?}"
        );
    }

    #[test]
    fn zoom_keeps_the_frame_under_the_pointer_and_stays_inside_the_clip() {
        let mut graph = GraphState::default();
        assert_view(&graph, 1000, (0.0, 1000.0));
        // Frame 250 stays a quarter of the way across.
        graph.zoom(1000, 0.25, 0.5);
        assert_view(&graph, 1000, (125.0, 625.0));
        graph.zoom(1000, 0.0, 0.0001);
        assert_view(&graph, 1000, (125.0, 135.0));
        graph.zoom(1000, 0.0, 1e9);
        assert!(!graph.is_zoomed());
    }

    #[test]
    fn short_clips_do_not_zoom_past_their_length() {
        let mut graph = GraphState::default();
        graph.zoom(4, 0.5, 0.1);
        assert_view(&graph, 4, (0.0, 4.0));
        assert_view(&graph, 0, (0.0, 1.0));
    }

    #[test]
    fn dragging_moves_the_range_and_stops_at_the_ends() {
        let mut graph = GraphState::default();
        assert!(!graph.pan_to(1000, 0.5));
        graph.zoom(1000, 0.5, 0.1);
        assert_view(&graph, 1000, (450.0, 550.0));
        graph.start_pan(1000, 0.5);
        assert!(graph.pan_to(1000, 0.2));
        assert_view(&graph, 1000, (480.0, 580.0));
        graph.pan_to(1000, 100.0);
        assert_view(&graph, 1000, (0.0, 100.0));
        assert!(graph.end_pan() && !graph.end_pan());
    }

    #[test]
    fn a_short_range_is_drawn_frame_by_frame_with_one_neighbour_each_side() {
        let rows = rows((0..20).map(|n| Some(f64::from(n))));
        let curve = curve(&rows, GraphMetric::Vmaf, (5.0, 8.0), 100);
        let frames: Vec<f64> = curve[0].iter().map(|point| point.0).collect();
        assert_eq!(frames, [4.0, 5.0, 6.0, 7.0, 8.0, 9.0]);
    }

    #[test]
    fn reducing_a_long_clip_keeps_single_bad_frames() {
        let mut scores = vec![Some(95.0); 100_000];
        scores[54_321] = Some(12.0);
        let rows = rows(scores);
        let curve = curve(&rows, GraphMetric::Vmaf, (0.0, 99_999.0), 800);
        let points: usize = curve.iter().map(Vec::len).sum();
        assert!(points <= 1604, "{points} points");
        assert!(curve[0].contains(&(54_321.0, 12.0)));
        assert!(curve[0].windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn a_missing_score_breaks_the_line() {
        let rows = rows([Some(1.0), Some(2.0), None, Some(3.0)]);
        let all = (0.0, 3.0);
        assert_eq!(
            curve(&rows, GraphMetric::Vmaf, all, 100),
            [vec![(0.0, 1.0), (1.0, 2.0)], vec![(3.0, 3.0)]]
        );
        assert!(curve(&rows, GraphMetric::Psnr, all, 100).is_empty());
        assert!(curve(&[], GraphMetric::Vmaf, all, 100).is_empty());
        // A file shorter than the others has nothing to draw past its end.
        assert!(curve(&rows, GraphMetric::Psnr, (50.0, 60.0), 100).is_empty());
    }

    #[test]
    fn value_axis_fits_the_scores_and_respects_the_metric_ceiling() {
        let (low, high) = value_range(GraphMetric::Vmaf, [80.0, 99.0].into_iter()).unwrap();
        assert!(low < 80.0 && low > 75.0);
        assert_eq!(high, 100.0);
        let (low, high) = value_range(GraphMetric::Ssim, [1.0, 1.0].into_iter()).unwrap();
        assert_eq!(high, 1.0);
        assert!(high - low >= 0.0019);
        let (low, high) = value_range(GraphMetric::Psnr, [0.0].into_iter()).unwrap();
        assert!(low == 0.0 && high >= 1.0);
        assert_eq!(value_range(GraphMetric::Psnr, std::iter::empty()), None);
        // SSIM of an inverted picture is negative and must stay on the plot.
        let (low, high) = value_range(GraphMetric::Ssim, [-0.49, 0.9].into_iter()).unwrap();
        assert!(low < -0.49 && high > 0.9 && high <= 1.0);
        let (low, high) = value_range(GraphMetric::Ssim, [-0.5, -0.4].into_iter()).unwrap();
        assert!(low < -0.5 && high > -0.4);
    }

    #[test]
    fn ticks_are_round_numbers() {
        let show = |low, high, count| -> Vec<String> {
            let (values, decimals) = ticks(low, high, count);
            values.iter().map(|v| format!("{v:.decimals$}")).collect()
        };
        assert_eq!(show(0.0, 100.0, 5), ["0", "20", "40", "60", "80", "100"]);
        assert_eq!(show(0.991, 0.9985, 4), ["0.992", "0.994", "0.996", "0.998"]);
        assert!(show(3.0, 3.0, 4).is_empty());
    }

    #[test]
    fn legend_hides_files_and_a_new_run_shows_them_again() {
        let mut graph = GraphState::default();
        graph.set_metric(GraphMetric::Ssim);
        graph.toggle(1);
        assert!(graph.is_shown(0) && !graph.is_shown(1) && !graph.is_shown(MAX_SERIES));
        graph.zoom(1000, 0.5, 0.5);
        graph.reset();
        assert!(graph.is_shown(1) && !graph.is_zoomed());
        let both = [GraphMetric::Vmaf, GraphMetric::Ssim];
        assert_eq!(graph.metric(&both), Some(GraphMetric::Ssim));
        assert_eq!(graph.metric(&both[..1]), Some(GraphMetric::Vmaf));
        assert_eq!(graph.metric(&[]), None);
    }

    #[test]
    fn values_are_found_by_frame_number() {
        let mut rows = rows([Some(1.0), Some(2.0), Some(3.0)]);
        rows.remove(1);
        assert_eq!(value_at(&rows, GraphMetric::Vmaf, 2), Some(3.0));
        assert_eq!(value_at(&rows, GraphMetric::Vmaf, 1), None);
    }
}
