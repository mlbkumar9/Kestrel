//! Small display helpers shared by pages and view models.

use kestrel_core::mkv::MediaMetadata;

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `h:mm:ss`, or `-` when the duration is unknown.
pub fn format_duration(seconds: Option<f64>) -> String {
    let Some(seconds) = seconds.filter(|value| value.is_finite() && *value >= 0.0) else {
        return "-".to_owned();
    };
    let total = seconds.round() as u64;
    format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
}

/// `hh:mm:ss` clock used by ETA and elapsed readouts.
pub fn format_clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.round() as u64
    } else {
        0
    };
    format!(
        "{:02}:{:02}:{:02}",
        total / 3600,
        total / 60 % 60,
        total % 60
    )
}

/// Readable codec name from an FFmpeg or MKVToolNix codec string.
pub fn codec_label(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let known = [
        ("hevc", "HEVC"),
        ("h.265", "HEVC"),
        ("h265", "HEVC"),
        ("avc", "H.264"),
        ("h264", "H.264"),
        ("h.264", "H.264"),
        ("av1", "AV1"),
        ("vp9", "VP9"),
        ("vp8", "VP8"),
        ("mpeg-4", "MPEG-4"),
        ("mpeg4", "MPEG-4"),
        ("mpeg-2", "MPEG-2"),
        ("mpeg2", "MPEG-2"),
        ("truehd", "TrueHD"),
        ("dts-hd", "DTS-HD"),
        ("dts", "DTS"),
        ("eac3", "E-AC3"),
        ("e-ac-3", "E-AC3"),
        ("ac3", "AC3"),
        ("ac-3", "AC3"),
        ("aac", "AAC"),
        ("opus", "Opus"),
        ("flac", "FLAC"),
        ("vorbis", "Vorbis"),
        ("mp3", "MP3"),
        ("pcm", "PCM"),
        ("subrip", "SRT"),
        ("srt", "SRT"),
        ("ass", "ASS"),
        ("ssa", "SSA"),
        ("webvtt", "VTT"),
        ("vtt", "VTT"),
        ("pgs", "PGS"),
        ("hdmv", "PGS"),
        ("dvd_subtitle", "VobSub"),
        ("vobsub", "VobSub"),
        ("mov_text", "mov_text"),
    ];
    for (needle, label) in known {
        if lower.contains(needle) {
            return label.to_owned();
        }
    }
    raw.to_owned()
}

/// Version number from the first line a tool prints, such as `7.1.1` or `95.0`.
pub fn tool_version(raw: &str) -> String {
    raw.split_whitespace()
        .map(|token| token.trim_start_matches('v'))
        .find(|token| token.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
        .map(|token| {
            token
                .chars()
                .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
                .collect::<String>()
        })
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| "git".to_owned())
}

pub fn channel_label(channels: Option<u32>) -> String {
    match channels {
        Some(1) => "1.0".to_owned(),
        Some(2) => "2.0".to_owned(),
        Some(6) => "5.1".to_owned(),
        Some(8) => "7.1".to_owned(),
        Some(count) => format!("{count}ch"),
        None => String::new(),
    }
}

/// HDR format of the video, or `SDR`.
pub fn hdr_label(meta: &MediaMetadata) -> &'static str {
    match &meta.video {
        Some(video) if video.hlg => "HLG",
        Some(video) if video.hdr => "HDR10",
        _ => "SDR",
    }
}

/// Codec, bit depth above 8, picture size and HDR format, such as `HEVC 10b 1920x1080`.
pub fn video_label(meta: &MediaMetadata) -> String {
    let mut parts = Vec::new();
    if let Some(codec) = &meta.video_codec {
        parts.push(codec_label(codec));
    }
    if let Some(video) = &meta.video {
        if let Some(depth) = video.bit_depth.filter(|depth| *depth > 8) {
            parts.push(format!("{depth}b"));
        }
        if let (Some(width), Some(height)) = (video.width, video.height) {
            parts.push(format!("{width}x{height}"));
        }
        if video.hdr {
            parts.push(hdr_label(meta).to_owned());
        }
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" ")
    }
}

/// The first `most` audio tracks with codec, channels and language, then how many are left out.
pub fn audio_label(meta: &MediaMetadata, most: usize) -> String {
    if meta.audio_tracks.is_empty() {
        return "none".to_owned();
    }
    let mut parts: Vec<String> = meta
        .audio_tracks
        .iter()
        .take(most)
        .map(|track| {
            let mut label = codec_label(&track.codec);
            let channels = channel_label(track.channels);
            if !channels.is_empty() {
                label = format!("{label} {channels}");
            }
            format!("{label} {}", track.language)
        })
        .collect();
    if meta.audio_tracks.len() > most {
        parts.push(format!("+{}", meta.audio_tracks.len() - most));
    }
    parts.join(", ")
}

/// Subtitle languages grouped by codec, such as `SRT eng, fre; PGS eng`.
pub fn subs_label(meta: &MediaMetadata) -> String {
    if meta.subtitle_tracks.is_empty() {
        return "none".to_owned();
    }
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for track in &meta.subtitle_tracks {
        let codec = codec_label(&track.codec);
        match groups.iter_mut().find(|(name, _)| *name == codec) {
            Some((_, languages)) => languages.push(&track.language),
            None => groups.push((codec, vec![&track.language])),
        }
    }
    groups
        .into_iter()
        .map(|(codec, languages)| format!("{codec} {}", languages.join(", ")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// A size ratio as a percentage: `31%`, or `0.4%` below one percent.
pub fn format_percent(ratio: f64) -> String {
    let percent = ratio * 100.0;
    if percent > 0.0 && percent < 0.95 {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

/// Bits per second as `8.2 Mb/s` or `640 kb/s`.
pub fn format_bitrate(bits: f64) -> String {
    if bits >= 1_000_000.0 {
        format!("{:.1} Mb/s", bits / 1_000_000.0)
    } else {
        format!("{:.0} kb/s", bits / 1000.0)
    }
}

/// Playback speed with two decimals when slow: `0.42x`, `1.9x`, `210x`.
pub fn format_speed(speed: f64) -> String {
    if speed < 1.0 {
        format!("{speed:.2}\u{d7}")
    } else if speed < 100.0 {
        format!("{speed:.1}\u{d7}")
    } else {
        format!("{speed:.0}\u{d7}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_decimal_units() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1_500_000), "1.5 MB");
        assert_eq!(format_size(18_400_000_000), "18.4 GB");
        assert_eq!(format_size(250_000_000_000), "250 GB");
    }

    #[test]
    fn durations_and_clocks() {
        assert_eq!(format_duration(Some(7900.4)), "2:11:40");
        assert_eq!(format_duration(None), "-");
        assert_eq!(format_clock(862.0), "00:14:22");
        assert_eq!(format_clock(f64::NAN), "00:00:00");
    }

    #[test]
    fn percentages_bit_rates_and_speeds() {
        assert_eq!(format_percent(0.312), "31%");
        assert_eq!(format_percent(1.27), "127%");
        assert_eq!(format_percent(0.004), "0.4%");
        assert_eq!(format_percent(0.0), "0%");
        assert_eq!(format_bitrate(8_240_000.0), "8.2 Mb/s");
        assert_eq!(format_bitrate(640_400.0), "640 kb/s");
        assert_eq!(format_speed(0.42), "0.42\u{d7}");
        assert_eq!(format_speed(1.94), "1.9\u{d7}");
        assert_eq!(format_speed(210.4), "210\u{d7}");
    }

    #[test]
    fn codec_names_are_normalised() {
        assert_eq!(codec_label("hevc"), "HEVC");
        assert_eq!(codec_label("HEVC/H.265/MPEG-H"), "HEVC");
        assert_eq!(codec_label("SubRip/SRT"), "SRT");
        assert_eq!(codec_label("weird"), "weird");
        assert_eq!(channel_label(Some(6)), "5.1");
        assert_eq!(
            tool_version("ffmpeg version 7.1.1-essentials_build"),
            "7.1.1"
        );
        assert_eq!(tool_version("mkvmerge v95.0 ('Fumbling') 64-bit"), "95.0");
        assert_eq!(tool_version("ffmpeg version N-1234-gabc"), "git");
    }
}
