//! Unit tests for `localpeer-media` hardware encoder probing and perceptual fingerprinting.

use localpeer_media::{
    DefaultPerceptualHasher, FfmpegMediaPipeline, HardwareEncoder, LiveIngestConfig, MediaPipeline,
    build_rtmp_ingest_args, parse_ffmpeg_encoders,
};

#[test]
fn parses_ffmpeg_encoders_in_hardware_priority_order() {
    let sample = "\
Encoders:
 V..... = Video
 ------
 V....D libx264              libx264 H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10
 V....D av1_amf              AMD AMF AV1 encoder
 V....D av1_nvenc            NVIDIA NVENC av1 encoder
 V....D libsvtav1            SVT-AV1(Scalable Video Technology for AV1) encoder
 V....D hevc_videotoolbox    VideoToolbox H.265 Encoder
";
    let parsed = parse_ffmpeg_encoders(sample);
    assert_eq!(
        parsed,
        vec![
            HardwareEncoder::Av1Nvenc,
            HardwareEncoder::Av1Amf,
            HardwareEncoder::HevcVideoToolbox,
            HardwareEncoder::SvtAv1Software,
            HardwareEncoder::X264Software,
        ]
    );
}

#[test]
fn perceptual_hash_is_stable_and_distinguishes_unrelated_media() {
    // Build a smooth synthetic waveform (resembles structured media frames).
    let mut wave_a: Vec<u8> = (0..16_384usize)
        .map(|i| (((i as f64 * 0.03).sin() + 1.0) * 120.0) as u8)
        .collect();
    let hash_a = DefaultPerceptualHasher::hash_bytes(&wave_a);
    assert_eq!(hash_a.hamming_distance(&hash_a), 0);

    // Mutate a small header/metadata slice -> Hamming distance stays very low.
    let mut wave_near = wave_a.clone();
    for b in &mut wave_near[..64] {
        *b = b.wrapping_add(5);
    }
    let hash_near = DefaultPerceptualHasher::hash_bytes(&wave_near);
    assert!(
        hash_a.hamming_distance(&hash_near) <= 4,
        "expected near-identical pHash, got distance {}",
        hash_a.hamming_distance(&hash_near)
    );

    // Invert waveform phase -> large Hamming distance.
    for b in &mut wave_a {
        *b = 255u8.saturating_sub(*b);
    }
    let hash_inverted = DefaultPerceptualHasher::hash_bytes(&wave_a);
    assert!(
        hash_a.hamming_distance(&hash_inverted) >= 40,
        "expected distant pHash, got distance {}",
        hash_a.hamming_distance(&hash_inverted)
    );
}

#[tokio::test]
async fn live_ffmpeg_probe_runs_cleanly_when_installed() {
    let pipeline = FfmpegMediaPipeline::default();
    match pipeline.probe_encoders().await {
        Ok(encoders) => {
            assert!(
                !encoders.is_empty(),
                "expected at least one encoder when ffmpeg is installed"
            );
        }
        Err(localpeer_media::MediaError::FfmpegNotFound) => {
            // Acceptable on minimal CI runners without ffmpeg preinstalled.
        }
        Err(other) => panic!("unexpected ffmpeg probe error: {other}"),
    }
}

#[test]
fn rtmp_live_ingest_args_support_cmaf_and_single_encode_simulcast_tee() {
    let base_cfg = LiveIngestConfig {
        rtmp_base_url: "rtmp://127.0.0.1:19350/live".to_string(),
        stream_key: "lp_live_testkey".to_string(),
        output_dir: std::path::PathBuf::from("live_out"),
        segment_secs: 2,
        simulcast_rtmp_url: None,
    };
    let hls_args = build_rtmp_ingest_args(&base_cfg);
    assert!(hls_args.contains(&"-listen".to_string()));
    assert!(hls_args.contains(&"rtmp://127.0.0.1:19350/live/lp_live_testkey".to_string()));
    assert!(hls_args.contains(&"fmp4".to_string()));
    assert!(hls_args.contains(&"init.mp4".to_string()));

    let mut sim_cfg = base_cfg.clone();
    sim_cfg.simulcast_rtmp_url = Some("rtmp://127.0.0.1:1935/live/mock-yt".to_string());
    let tee_args = build_rtmp_ingest_args(&sim_cfg);
    assert!(tee_args.contains(&"tee".to_string()));
    assert!(
        tee_args
            .iter()
            .any(|a| a.contains("[f=flv:onfail=ignore]rtmp://127.0.0.1:1935/live/mock-yt"))
    );
    assert!(
        tee_args.iter().any(|a| a.contains("hls_list_size=0")),
        "tee HLS branch must keep hls_list_size=0 so VOD playlists never drop segments"
    );
}

#[tokio::test]
async fn simulcast_rtmp_url_blocks_tee_injection_and_escapes_windows_drive_colon() {
    use localpeer_media::FfmpegLiveIngest;

    // 1. Hostile FFmpeg `tee` separator / option injection MUST be rejected.
    for hostile in [
        "rtmp://127.0.0.1:1935/live/k|[f=rawvideo]/tmp/pwn",
        "rtmp://127.0.0.1:1935/live/k[f=flv]",
        "rtmp://127.0.0.1:1935/live/k'evil",
        "rtmp://127.0.0.1:1935/live/k\nnewline",
        "http://127.0.0.1:1935/live/wrong-scheme",
    ] {
        let cfg = LiveIngestConfig {
            rtmp_base_url: "rtmp://127.0.0.1:19350/live".to_string(),
            stream_key: "lp_live_test".to_string(),
            output_dir: std::path::PathBuf::from("live_out"),
            segment_secs: 2,
            simulcast_rtmp_url: Some(hostile.to_string()),
        };
        let args = build_rtmp_ingest_args(&cfg);
        assert!(
            !args.contains(&"tee".to_string()),
            "hostile simulcast URL `{hostile}` must never reach FFmpeg tee muxer"
        );
        let spawn_err = FfmpegLiveIngest::spawn("ffmpeg-does-not-need-to-exist", &cfg).await;
        assert!(
            spawn_err.is_err(),
            "FfmpegLiveIngest::spawn must reject hostile simulcast URL `{hostile}`"
        );
    }

    // 2. Windows drive-letter colon inside `hls_segment_filename` MUST be escaped as `\:` in `tee`.
    let win_cfg = LiveIngestConfig {
        rtmp_base_url: "rtmp://127.0.0.1:19350/live".to_string(),
        stream_key: "lp_win".to_string(),
        output_dir: std::path::PathBuf::from("C:/Users/creator/live_out"),
        segment_secs: 2,
        simulcast_rtmp_url: Some("rtmp://127.0.0.1:1935/live/safe".to_string()),
    };
    let win_args = build_rtmp_ingest_args(&win_cfg);
    assert!(
        win_args
            .iter()
            .any(|a| a.contains("hls_segment_filename=C\\:/Users/creator/live_out/seg_%06d.m4s")),
        "expected escaped drive colon in tee args: {win_args:?}"
    );
}

#[tokio::test]
async fn streaming_perceptual_hash_matches_in_memory_hash_on_large_file() {
    use localpeer_media::PerceptualHasher;

    // Exceed the 1 MiB streaming threshold (`1.5 MiB`) so `compute_phash` exercises chunked streaming.
    let bytes: Vec<u8> = (0..(1536 * 1024usize))
        .map(|i| (((i as f64 * 0.017).sin() + 1.0) * 120.0) as u8)
        .collect();
    let expected = DefaultPerceptualHasher::hash_bytes(&bytes);

    let tmp_path = std::env::temp_dir().join(format!(
        "localpeer-phash-stream-{}.bin",
        std::process::id()
    ));
    tokio::fs::write(&tmp_path, &bytes).await.unwrap();
    let streamed = DefaultPerceptualHasher
        .compute_phash(&tmp_path)
        .await
        .expect("streaming compute_phash");
    let _ = tokio::fs::remove_file(&tmp_path).await;

    assert_eq!(
        streamed, expected,
        "streaming compute_phash on >1 MiB file must match hash_bytes bit-for-bit"
    );
}

#[test]
fn visual_2d_dhash_is_resilient_to_reencode_noise_and_distinguishes_scenes() {
    use localpeer_media::visual_dhash_from_gray_9x9;

    // Scene A: diagonal luminance gradient across a 9x9 grayscale frame.
    let mut scene_a = [0u8; 81];
    for r in 0..9usize {
        for c in 0..9usize {
            scene_a[r * 9 + c] = ((r * 14 + c * 14) as u8).saturating_add(20);
        }
    }
    let hash_a = visual_dhash_from_gray_9x9(&scene_a);

    // Simulate H.264 -> AV1 re-encode brightness offset + minor quantization jitter (+/- 2 levels).
    let mut reencoded_a = [0u8; 81];
    for (idx, &px) in scene_a.iter().enumerate() {
        let jitter: i16 = if idx % 3 == 0 { 2 } else if idx % 5 == 0 { -2 } else { 0 };
        reencoded_a[idx] = (i16::from(px) + 18 + jitter).clamp(0, 255) as u8;
    }
    let hash_reencoded = visual_dhash_from_gray_9x9(&reencoded_a);
    assert!(
        hash_a.hamming_distance(&hash_reencoded) <= 4,
        "2D visual dHash must stay within tight Hamming tolerance across brightness/codec noise (got {})",
        hash_a.hamming_distance(&hash_reencoded)
    );

    // Scene B: opposite checkerboard / inverted gradient -> large Hamming distance.
    let mut scene_b = [0u8; 81];
    for r in 0..9usize {
        for c in 0..9usize {
            scene_b[r * 9 + c] = if (r + c) % 2 == 0 { 240 } else { 15 };
        }
    }
    let hash_b = visual_dhash_from_gray_9x9(&scene_b);
    assert!(
        hash_a.hamming_distance(&hash_b) >= 40,
        "unrelated visual scenes must have large Hamming distance (got {})",
        hash_a.hamming_distance(&hash_b)
    );
}

#[test]
fn luma_dct_hash_is_resilient_to_brightness_and_noise_and_distinguishes_scenes() {
    use localpeer_media::{audio_energy_dhash_from_pcm_i16, luma_dct_hash_from_gray_32x32};

    let mut scene_a = [0u8; 1024];
    for r in 0..32usize {
        for c in 0..32usize {
            // Structured multi-frequency synthetic frame (unlike a pure linear ramp whose
            // higher DCT-II AC modes vanish identically to ~0.0).
            let rf = r as f64;
            let cf = c as f64;
            let v = 128.0
                + 45.0 * (rf * 0.22).sin() * (cf * 0.19).cos()
                + 30.0 * (rf * 0.41 + cf * 0.31).cos()
                + 18.0 * (cf * 0.57 - rf * 0.13).sin();
            scene_a[r * 32 + c] = v.clamp(0.0, 255.0) as u8;
        }
    }
    let hash_a = luma_dct_hash_from_gray_32x32(&scene_a);
    assert_eq!(hash_a.hamming_distance(&hash_a), 0);

    // Apply brightness shift + minor quantization noise simulating a re-encode.
    let mut scene_a_reenc = [0u8; 1024];
    for (i, &px) in scene_a.iter().enumerate() {
        let jitter = ((i * 7) % 5) as i16 - 2;
        scene_a_reenc[i] = (px as i16 + 18 + jitter).clamp(0, 255) as u8;
    }
    let hash_reenc = luma_dct_hash_from_gray_32x32(&scene_a_reenc);
    assert!(
        hash_a.hamming_distance(&hash_reenc) <= 12,
        "32x32 luma DCT hash must stay close across brightness/noise (got {})",
        hash_a.hamming_distance(&hash_reenc)
    );

    // Unrelated high-contrast horizontal stripe pattern -> large distance.
    let mut scene_b = [0u8; 1024];
    for r in 0..32usize {
        for c in 0..32usize {
            scene_b[r * 32 + c] = if (r / 4) % 2 == 0 { 230 } else { 20 };
        }
    }
    let hash_b = luma_dct_hash_from_gray_32x32(&scene_b);
    assert!(
        hash_a.hamming_distance(&hash_b) >= 40,
        "unrelated scenes must diverge strongly in DCT hash (got {})",
        hash_a.hamming_distance(&hash_b)
    );

    // Audio energy dHash: identical under uniform gain scaling, divergent across distinct envelopes.
    let env_a: Vec<i16> = (0..12_900usize)
        .map(|i| {
            let amp = (((i as f64) * 0.004).sin() * 0.5 + 0.5) * 10_000.0;
            (((i as f64) * 0.2).sin() * amp) as i16
        })
        .collect();
    let env_a_louder: Vec<i16> = env_a.iter().map(|&s| s.saturating_mul(2)).collect();
    let env_b: Vec<i16> = env_a.iter().rev().copied().collect();

    let ha = audio_energy_dhash_from_pcm_i16(&env_a);
    let ha_loud = audio_energy_dhash_from_pcm_i16(&env_a_louder);
    let hb = audio_energy_dhash_from_pcm_i16(&env_b);
    assert!(
        ha.hamming_distance(&ha_loud) <= 2,
        "audio energy dHash must be invariant to uniform gain scaling (got {})",
        ha.hamming_distance(&ha_loud)
    );
    assert!(
        ha.hamming_distance(&hb) >= 40,
        "reversed audio envelope must diverge strongly (got {})",
        ha.hamming_distance(&hb)
    );
}
