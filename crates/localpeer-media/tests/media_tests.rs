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
}
