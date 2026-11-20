//! Rolling HLS archive: one recording that serves the live view, its rewind
//! window, the review timeline and clip downloads.
//!
//! The recorders (`scripts/bmo_camera_recorder*.sh`) write short MPEG-TS
//! segments with ffmpeg's HLS muxer to
//! `<root>/<YYYY-MM-DD>/<HH>/<epoch>-<seq>-<run>-<duration_us>.ts`:
//! - `epoch`: Unix seconds when ffmpeg opened the segment (also the local
//!   date/hour of its folder).
//! - `seq`: media sequence number, continued across recorder restarts, so a
//!   sliding live playlist keeps stable numbers.
//! - `run`: recorder run, +1 on every ffmpeg restart. Timestamps restart with
//!   each run, so a run change is an HLS discontinuity, and `run` doubles as
//!   the discontinuity sequence number.
//! - `duration_us`: exact segment length, written by ffmpeg when it closes
//!   the file (a segment still being written is not visible yet).
//!
//! Everything here is a pure function of those names: no index or database.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Local, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde::Serialize;

/// Default rewind window of the live playlist (`BMO_LIVE_DVR_SECONDS`).
pub const DEFAULT_LIVE_WINDOW_SECONDS: i64 = 3600;
/// Longest live rewind window accepted from the environment.
const MAX_LIVE_WINDOW_SECONDS: i64 = 6 * 3600;
/// Longest span a recorded (VOD) playlist may cover.
pub const MAX_VOD_SECONDS: i64 = 3 * 3600;
/// Longest clip `clip.mp4` exports in one request.
pub const MAX_CLIP_SECONDS: i64 = 30 * 60;
/// Longest span one coverage request may cover.
pub const MAX_COVERAGE_SECONDS: i64 = 8 * 24 * 3600;
/// Safety cap on the segments read for one request.
const MAX_SEGMENTS: usize = 400_000;
/// Segments longer than this are not something the recorders write.
const MAX_SEGMENT_US: u64 = 60_000_000;
/// Gaps shorter than this still count as continuous recording on the
/// timeline (segment start times are only second-accurate).
const COVERAGE_GAP_MS: i64 = 3_000;

/// One finished archive segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Wall-clock start in Unix milliseconds (second-accurate).
    pub start_ms: i64,
    /// Exact length in microseconds.
    pub duration_us: u64,
    /// Media sequence number.
    pub seq: u64,
    /// Recorder run (discontinuity sequence number).
    pub run: u64,
    /// Path relative to the archive root: `<date>/<hour>/<file>`.
    pub path: String,
}

impl Segment {
    /// Wall-clock end in Unix milliseconds.
    pub fn end_ms(&self) -> i64 {
        self.start_ms + (self.duration_us / 1000) as i64
    }
}

/// A stretch of continuous recording, for the timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    /// First recorded instant.
    pub start: DateTime<Utc>,
    /// Last recorded instant.
    pub end: DateTime<Utc>,
}

/// Live rewind window in seconds, from `BMO_LIVE_DVR_SECONDS`.
pub fn live_window_seconds() -> i64 {
    match std::env::var("BMO_LIVE_DVR_SECONDS") {
        Ok(value) => match value.parse::<i64>() {
            Ok(seconds) if (60..=MAX_LIVE_WINDOW_SECONDS).contains(&seconds) => seconds,
            _ => {
                tracing::warn!(
                    value,
                    default = DEFAULT_LIVE_WINDOW_SECONDS,
                    "invalid BMO_LIVE_DVR_SECONDS; using default"
                );
                DEFAULT_LIVE_WINDOW_SECONDS
            }
        },
        Err(_) => DEFAULT_LIVE_WINDOW_SECONDS,
    }
}

/// `(epoch, seq, run, duration_us)` from a segment file name.
fn parse_name(name: &str) -> Option<(i64, u64, u64, u64)> {
    let mut parts = name.strip_suffix(".ts")?.split('-');
    let mut next = || -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let epoch = i64::try_from(next()?).ok()?;
    let seq = next()?;
    let run = next()?;
    let duration_us = next()?;
    if parts.next().is_some() || duration_us == 0 || duration_us > MAX_SEGMENT_US {
        return None;
    }
    Some((epoch, seq, run, duration_us))
}

fn is_date_dir(value: &str) -> bool {
    value.len() == 10 && NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
}

fn is_hour_dir(value: &str) -> bool {
    value.len() == 2 && value.parse::<u8>().is_ok_and(|hour| hour < 24)
}

/// Whether `<date>/<hour>/<file>` names an archive segment (request
/// validation: no traversal, only names the recorders write).
pub fn is_segment_path(date: &str, hour: &str, file: &str) -> bool {
    is_date_dir(date) && is_hour_dir(hour) && parse_name(file).is_some()
}

/// Absolute path of a validated segment.
pub fn segment_file(root: &Path, date: &str, hour: &str, file: &str) -> Option<PathBuf> {
    is_segment_path(date, hour, file).then(|| root.join(date).join(hour).join(file))
}

/// Local `(date, hour)` folders that can hold segments started in
/// `[from, to]`, one hour of margin on each side.
fn hour_dirs(from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<(String, String)> {
    let mut dirs = BTreeSet::new();
    let mut at = from - chrono::Duration::hours(1);
    let end = to + chrono::Duration::hours(1);
    while at <= end {
        let local = at.with_timezone(&Local);
        dirs.insert((
            local.format("%Y-%m-%d").to_string(),
            local.format("%H").to_string(),
        ));
        at += chrono::Duration::minutes(30);
    }
    dirs.into_iter().collect()
}

/// Finished segments overlapping `[from, to]`, in sequence order.
pub fn scan(root: &Path, from: DateTime<Utc>, to: DateTime<Utc>) -> std::io::Result<Vec<Segment>> {
    let from_ms = from.timestamp_millis();
    let to_ms = to.timestamp_millis();
    let mut segments = Vec::new();
    for (date, hour) in hour_dirs(from, to) {
        let dir = root.join(&date).join(&hour);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((epoch, seq, run, duration_us)) = parse_name(name) else {
                continue;
            };
            let segment = Segment {
                start_ms: epoch.saturating_mul(1000),
                duration_us,
                seq,
                run,
                path: format!("{date}/{hour}/{name}"),
            };
            if segment.end_ms() <= from_ms || segment.start_ms > to_ms {
                continue;
            }
            if segments.len() >= MAX_SEGMENTS {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "archive scan exceeds its safety limit",
                ));
            }
            segments.push(segment);
        }
    }
    segments.sort_by_key(|segment| segment.seq);
    segments.dedup_by_key(|segment| segment.seq);
    Ok(segments)
}

/// Keep only the segments after the last gap in sequence numbers.
///
/// A live playlist numbers segments by position from `EXT-X-MEDIA-SEQUENCE`,
/// so a missing segment inside the window would renumber everything after
/// it between reloads. Recorder restarts do not leave gaps (they continue the
/// sequence), so this only trims after a lost or deleted file.
pub fn contiguous_tail(mut segments: Vec<Segment>) -> Vec<Segment> {
    let cut = segments
        .windows(2)
        .rposition(|pair| pair[1].seq != pair[0].seq + 1)
        .map_or(0, |index| index + 1);
    segments.drain(..cut);
    segments
}

/// Render an HLS media playlist. `prefix` goes before each segment's
/// relative path; `vod` closes it (`EXT-X-ENDLIST`) for recorded ranges.
pub fn render_playlist(segments: &[Segment], prefix: &str, vod: bool) -> String {
    let target = segments
        .iter()
        .map(|segment| segment.duration_us.div_ceil(1_000_000))
        .max()
        .unwrap_or(1)
        .max(1);
    let first = segments.first();
    let mut out = String::with_capacity(96 + segments.len() * 72);
    out.push_str("#EXTM3U\n#EXT-X-VERSION:6\n");
    out.push_str(&format!("#EXT-X-TARGETDURATION:{target}"));
    out.push('\n');
    out.push_str(&format!(
        "#EXT-X-MEDIA-SEQUENCE:{}",
        first.map_or(0, |s| s.seq)
    ));
    out.push('\n');
    out.push_str(&format!(
        "#EXT-X-DISCONTINUITY-SEQUENCE:{}",
        first.map_or(0, |s| s.run)
    ));
    out.push('\n');
    if vod {
        out.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n");
    }
    out.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
    let mut previous: Option<&Segment> = None;
    for segment in segments {
        let break_before = previous
            .is_some_and(|previous| previous.run != segment.run || previous.seq + 1 != segment.seq);
        if break_before {
            out.push_str("#EXT-X-DISCONTINUITY\n");
        }
        // The date only where the timeline restarts: players extrapolate it
        // from the durations, and it keeps an hour-long playlist small.
        if previous.is_none() || break_before {
            if let Some(start) = DateTime::<Utc>::from_timestamp_millis(segment.start_ms) {
                out.push_str(&format!(
                    "#EXT-X-PROGRAM-DATE-TIME:{}",
                    start.to_rfc3339_opts(SecondsFormat::Millis, true)
                ));
                out.push('\n');
            }
        }
        out.push_str(&format!(
            "#EXTINF:{}.{:06},\n{prefix}{}",
            segment.duration_us / 1_000_000,
            segment.duration_us % 1_000_000,
            segment.path
        ));
        out.push('\n');
        previous = Some(segment);
    }
    if vod {
        out.push_str("#EXT-X-ENDLIST\n");
    }
    out
}

/// Merge segments into continuous recording spans.
pub fn coverage(segments: &[Segment]) -> Vec<Span> {
    let mut ordered: Vec<&Segment> = segments.iter().collect();
    ordered.sort_by_key(|segment| segment.start_ms);
    let mut spans: Vec<(i64, i64)> = Vec::new();
    for segment in ordered {
        match spans.last_mut() {
            Some((_, end)) if segment.start_ms <= *end + COVERAGE_GAP_MS => {
                *end = (*end).max(segment.end_ms());
            }
            _ => spans.push((segment.start_ms, segment.end_ms())),
        }
    }
    spans
        .into_iter()
        .filter_map(|(start, end)| {
            Some(Span {
                start: Utc.timestamp_millis_opt(start).single()?,
                end: Utc.timestamp_millis_opt(end).single()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start_s: i64, seq: u64, run: u64) -> Segment {
        Segment {
            start_ms: start_s * 1000,
            duration_us: 2_000_000,
            seq,
            run,
            path: format!("2026-11-20/10/{start_s}-{seq}-{run}-2000000.ts"),
        }
    }

    #[test]
    fn names_written_by_the_recorders_parse() {
        assert_eq!(
            parse_name("1795130644-500-7-2000000.ts"),
            Some((1_795_130_644, 500, 7, 2_000_000))
        );
        assert_eq!(parse_name("1795130644-500-7-%t.ts"), None);
        assert_eq!(parse_name("1795130644-500-7-0.ts"), None);
        assert_eq!(parse_name("1795130644-500-2000000.ts"), None);
        assert_eq!(parse_name("1795130644-500-7-2000000-1.ts"), None);
        assert_eq!(parse_name("1795130644-500-7-2000000.ts.tmp"), None);
        assert_eq!(parse_name("-500-7-2000000.ts"), None);
    }

    #[test]
    fn segment_paths_reject_traversal_and_foreign_files() {
        assert!(is_segment_path("2026-11-20", "09", "1-2-3-2000000.ts"));
        assert!(!is_segment_path("2026-11-20", "24", "1-2-3-2000000.ts"));
        assert!(!is_segment_path("..", "09", "1-2-3-2000000.ts"));
        assert!(!is_segment_path("2026-11-20", "9", "1-2-3-2000000.ts"));
        assert!(!is_segment_path("2026-11-20", "09", "../cat-events.json"));
        assert!(!is_segment_path("2026-11-20", "09", "13-45-00.mp4"));
    }

    #[test]
    fn playlist_marks_recorder_restarts_and_dates_only_there() {
        let segments = vec![
            segment(100, 10, 1),
            segment(102, 11, 1),
            segment(110, 12, 2),
        ];
        let playlist = render_playlist(&segments, "archive/", false);
        assert!(playlist.contains("#EXT-X-MEDIA-SEQUENCE:10\n"));
        assert!(playlist.contains("#EXT-X-DISCONTINUITY-SEQUENCE:1\n"));
        assert_eq!(playlist.matches("#EXT-X-DISCONTINUITY\n").count(), 1);
        assert_eq!(playlist.matches("#EXT-X-PROGRAM-DATE-TIME:").count(), 2);
        assert!(playlist.contains("#EXT-X-PROGRAM-DATE-TIME:1970-01-01T00:01:50.000Z\n"));
        assert!(
            playlist.contains("#EXTINF:2.000000,\narchive/2026-11-20/10/100-10-1-2000000.ts\n")
        );
        assert!(!playlist.contains("ENDLIST"));
        let vod = render_playlist(&segments, "", true);
        assert!(vod.contains("#EXT-X-PLAYLIST-TYPE:VOD\n"));
        assert!(vod.ends_with("#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn target_duration_rounds_the_longest_segment_up() {
        let mut long = segment(100, 1, 1);
        long.duration_us = 4_040_000;
        let playlist = render_playlist(&[segment(96, 0, 1), long], "", true);
        assert!(playlist.contains("#EXT-X-TARGETDURATION:5\n"));
    }

    #[test]
    fn live_window_starts_after_the_last_sequence_gap() {
        let segments = vec![
            segment(100, 1, 1),
            segment(102, 2, 1),
            segment(106, 4, 1),
            segment(108, 5, 2),
        ];
        let tail = contiguous_tail(segments);
        assert_eq!(tail.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![4, 5]);
    }

    #[test]
    fn coverage_merges_small_gaps_and_splits_outages() {
        let segments = vec![
            segment(100, 1, 1),
            segment(103, 2, 1),
            segment(200, 3, 2),
            segment(202, 4, 2),
        ];
        let spans = coverage(&segments);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].start.timestamp(), 100);
        assert_eq!(spans[0].end.timestamp(), 105);
        assert_eq!(spans[1].start.timestamp(), 200);
        assert_eq!(spans[1].end.timestamp(), 204);
    }

    #[test]
    fn scan_reads_only_overlapping_segments_in_sequence_order() {
        let root = std::env::temp_dir().join(format!("bmo-archive-test-{}", std::process::id()));
        let start = Utc::now() - chrono::Duration::minutes(10);
        let local = start.with_timezone(&Local);
        let dir = root
            .join(local.format("%Y-%m-%d").to_string())
            .join(local.format("%H").to_string());
        fs::create_dir_all(&dir).expect("dir");
        let epoch = start.timestamp();
        for (offset, seq) in [(0, 41), (2, 42), (4, 43)] {
            fs::write(
                dir.join(format!("{}-{seq}-3-2000000.ts", epoch + offset)),
                b"",
            )
            .expect("segment");
        }
        fs::write(dir.join("garbage.ts"), b"").expect("garbage");
        let from = DateTime::<Utc>::from_timestamp(epoch + 3, 0).expect("from");
        let to = DateTime::<Utc>::from_timestamp(epoch + 60, 0).expect("to");
        let found = scan(&root, from, to).expect("scan");
        fs::remove_dir_all(&root).expect("cleanup");
        assert_eq!(
            found.iter().map(|s| s.seq).collect::<Vec<_>>(),
            vec![42, 43]
        );
    }
}
