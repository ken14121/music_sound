//! 音声ファイルを 48kHz / ステレオ / f32 に変換しながら読む。

use std::fs::File;
use std::path::Path;

use mix_core::{BLOCK_SAMPLES, CHANNELS, SAMPLE_RATE};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;

/// 対応する拡張子
pub const EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg", "oga"];

pub struct ClipDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    raw: Vec<f32>,
    converter: Option<RateConverter>,
    rate: Option<u32>,
    finished: bool,
}

impl ClipDecoder {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("ファイルを開けません: {e}"))?;
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(extension);
        }
        let format = symphonia::default::get_probe()
            .probe(&hint, stream, Default::default(), Default::default())
            .map_err(|_| "対応していない形式か、壊れたファイルです".to_string())?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or("音声が入っていません")?;
        let parameters = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or("音声の形式が分かりません")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(parameters, &AudioDecoderOptions::default())
            .map_err(|_| "対応していない音声形式です".to_string())?;
        let track_id = track.id;
        Ok(Self {
            format,
            decoder,
            track_id,
            raw: Vec::new(),
            converter: None,
            rate: None,
            finished: false,
        })
    }

    /// 変換した音を `out` に足す。終わりに達したら `false` を返す。
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, String> {
        if self.finished {
            return Ok(false);
        }
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                // 途中で壊れているファイルは、そこまでを使う
                Ok(None) | Err(_) => return self.finish(out),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let buffer = match self.decoder.decode(&packet) {
                Ok(buffer) => buffer,
                Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
                Err(_) => return self.finish(out),
            };
            let rate = buffer.spec().rate();
            let channels = buffer.num_planes();
            if channels == 0 || rate == 0 {
                continue;
            }
            if self.rate.is_some_and(|before| before != rate) {
                return self.finish(out); // 途中で形式が変わるファイル。先頭の部分だけ使う
            }
            self.rate = Some(rate);
            buffer.copy_to_vec_interleaved(&mut self.raw);
            let stereo = to_stereo(&self.raw, channels);
            if rate == SAMPLE_RATE {
                out.extend_from_slice(&stereo);
            } else {
                if self.converter.is_none() {
                    self.converter = Some(RateConverter::new(rate)?);
                }
                if let Some(converter) = &mut self.converter {
                    converter.push(&stereo, out)?;
                }
            }
            return Ok(true);
        }
    }

    fn finish(&mut self, out: &mut Vec<f32>) -> Result<bool, String> {
        self.finished = true;
        if let Some(converter) = &mut self.converter {
            converter.flush(out)?;
        }
        Ok(false)
    }
}

fn to_stereo(samples: &[f32], channels: usize) -> Vec<f32> {
    let clean = |s: f32| if s.is_finite() { s } else { 0.0 };
    samples
        .chunks_exact(channels)
        .flat_map(|frame| match *frame {
            [mono] => [clean(mono); 2],
            [left, right] => [clean(left), clean(right)],
            // 5.1chなど。中央(3番目)に声が入っていることが多いので左右に足す
            [left, right, center, ..] => {
                let center = clean(center) * std::f32::consts::FRAC_1_SQRT_2;
                [clean(left) + center, clean(right) + center]
            }
            [] => [0.0; 2],
        })
        .collect()
}

/// 48kHzへの変換
struct RateConverter {
    resampler: Async<f32>,
    pending: Vec<f32>,
    output: Vec<f32>,
    /// 変換器の遅延で先頭に付く無音の、まだ捨てていないフレーム数
    skip: usize,
    received: usize,
    emitted: usize,
    ratio: f64,
}

impl RateConverter {
    const CHUNK: usize = 1024;

    fn new(rate: u32) -> Result<Self, String> {
        let ratio = SAMPLE_RATE as f64 / rate as f64;
        let resampler = Async::new_sinc(
            ratio,
            1.0,
            &SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: None,
                oversampling_factor: 256,
                interpolation: SincInterpolationType::Quadratic,
                window: WindowFunction::BlackmanHarris2,
            },
            Self::CHUNK,
            CHANNELS,
            FixedAsync::Input,
        )
        .map_err(|e| format!("この周波数は変換できません: {e}"))?;
        Ok(Self {
            skip: resampler.output_delay(),
            output: vec![0.0; resampler.output_frames_max() * CHANNELS],
            resampler,
            pending: Vec::new(),
            received: 0,
            emitted: 0,
            ratio,
        })
    }

    fn push(&mut self, stereo: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        self.received += stereo.len() / CHANNELS;
        self.pending.extend_from_slice(stereo);
        self.convert(out)
    }

    fn convert(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        let mut used = 0;
        while (self.pending.len() - used) / CHANNELS >= Self::CHUNK {
            let input = InterleavedSlice::new(&self.pending[used..], CHANNELS, Self::CHUNK)
                .map_err(|e| e.to_string())?;
            let capacity = self.output.len() / CHANNELS;
            let mut output = InterleavedSlice::new_mut(&mut self.output[..], CHANNELS, capacity)
                .map_err(|e| e.to_string())?;
            let (_, frames) = self
                .resampler
                .process_into_buffer(&input, &mut output, None)
                .map_err(|e| e.to_string())?;
            used += Self::CHUNK * CHANNELS;
            let skip = self.skip.min(frames);
            self.skip -= skip;
            self.emitted += frames - skip;
            out.extend_from_slice(&self.output[skip * CHANNELS..frames * CHANNELS]);
        }
        self.pending.drain(..used);
        Ok(())
    }

    /// 変換器の中に残っている音を押し出し、元の長さにそろえる。
    fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        let expected = (self.received as f64 * self.ratio).round() as usize;
        while self.emitted < expected {
            let missing = Self::CHUNK - self.pending.len() / CHANNELS;
            self.pending
                .extend(std::iter::repeat_n(0.0, missing * CHANNELS));
            self.convert(out)?;
        }
        out.truncate(out.len() - (self.emitted - expected) * CHANNELS);
        Ok(())
    }
}

/// 追加時に測る値
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measured {
    pub seconds: f64,
    /// 聞こえる大きさ
    pub lufs: f32,
    pub peak: f32,
}

/// 効果音の長さの上限。誤って長い動画の音声などを入れたときに、処理が終わらないのを防ぐ。
pub const MAX_SECONDS: f64 = 60.0 * 60.0;

/// ファイル全体を読んで、長さと大きさを測る。
pub fn measure(path: &Path) -> Result<Measured, String> {
    let mut decoder = ClipDecoder::open(path)?;
    let mut meter = ebur128::EbuR128::new(CHANNELS as u32, SAMPLE_RATE, ebur128::Mode::I)
        .map_err(|e| e.to_string())?;
    // 0.4秒未満の音はEBU R128で測れない。全体の平均で代用する
    let mut fallback = mix_core::LoudnessMeter::new(f64::MAX);
    let (mut power, mut blocks) = (0.0f64, 0usize);
    let (mut frames, mut peak) = (0usize, 0f32);
    let mut chunk = Vec::new();
    loop {
        chunk.clear();
        let more = decoder.read(&mut chunk)?;
        frames += chunk.len() / CHANNELS;
        peak = chunk.iter().fold(peak, |p, s| p.max(s.abs()));
        meter.add_frames_f32(&chunk).map_err(|e| e.to_string())?;
        for block in chunk.chunks(BLOCK_SAMPLES) {
            power += fallback.block_power(block) * block.len() as f64;
            blocks += block.len();
        }
        if frames as f64 / SAMPLE_RATE as f64 > MAX_SECONDS {
            return Err("長すぎます(1時間まで)".into());
        }
        if !more {
            break;
        }
    }
    if frames == 0 {
        return Err("音声が入っていません".into());
    }
    let lufs = meter
        .loudness_global()
        .ok()
        .filter(|l| l.is_finite() && *l > -70.0)
        .unwrap_or_else(|| -0.691 + 10.0 * (power / blocks.max(1) as f64).max(1e-10).log10());
    Ok(Measured {
        seconds: frames as f64 / SAMPLE_RATE as f64,
        lufs: lufs as f32,
        peak,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// テスト用のWAV(16bit)を書き出す。
    pub(crate) fn write_wav(path: &Path, rate: u32, channels: u16, samples: &[f32]) {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s * 32767.0) as i16).to_le_bytes())
            .collect();
        let align = channels * 2;
        let mut file = File::create(path).unwrap();
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + data.len() as u32).to_le_bytes())
            .unwrap();
        file.write_all(b"WAVEfmt ").unwrap();
        file.write_all(&16u32.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&channels.to_le_bytes()).unwrap();
        file.write_all(&rate.to_le_bytes()).unwrap();
        file.write_all(&(rate * align as u32).to_le_bytes())
            .unwrap();
        file.write_all(&align.to_le_bytes()).unwrap();
        file.write_all(&16u16.to_le_bytes()).unwrap();
        file.write_all(b"data").unwrap();
        file.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        file.write_all(&data).unwrap();
    }

    pub(crate) fn sine(hz: f64, amplitude: f64, rate: u32, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize)
            .map(|n| {
                (amplitude * (std::f64::consts::TAU * hz * n as f64 / rate as f64).sin()) as f32
            })
            .collect()
    }

    pub(crate) fn temp(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("mix-engine-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join(name)
    }

    fn read_all(path: &Path) -> Vec<f32> {
        let mut decoder = ClipDecoder::open(path).unwrap();
        let mut out = Vec::new();
        while decoder.read(&mut out).unwrap() {}
        out
    }

    #[test]
    fn different_rates_keep_length_pitch_and_level() {
        for rate in [22_050, 44_100, 48_000, 96_000] {
            let path = temp(&format!("rate{rate}.wav"));
            write_wav(&path, rate, 1, &sine(440.0, 0.5, rate, 1.0));
            let out = read_all(&path);
            assert_eq!(out.len(), 48_000 * 2, "{rate}Hz");
            let left: Vec<f32> = out.chunks_exact(2).map(|f| f[0]).collect();
            // 途中の波形が、48kHzで作った正弦波と重なる
            let expected = sine(440.0, 0.5, 48_000, 1.0);
            let error = left[2000..46_000]
                .iter()
                .zip(&expected[2000..46_000])
                .fold(0f32, |e, (a, b)| e.max((a - b).abs()));
            // 変換器の遅延は整数にならないので、1サンプル(0.02ms)未満のずれは残る
            assert!(error < 0.029, "{rate}Hz: 誤差 {error}");
        }
    }

    #[test]
    fn loudness_is_measured_even_for_very_short_sounds() {
        let long = temp("long.wav");
        write_wav(&long, 48_000, 1, &sine(1000.0, 0.1, 48_000, 2.0));
        let short = temp("short.wav");
        write_wav(&short, 48_000, 1, &sine(1000.0, 0.1, 48_000, 0.1));
        let (long, short) = (measure(&long).unwrap(), measure(&short).unwrap());
        assert!((long.lufs + 20.0).abs() < 0.3, "{long:?}");
        assert!((short.lufs - long.lufs).abs() < 1.0, "{short:?}");
        assert!((short.seconds - 0.1).abs() < 0.001);
        assert!((long.peak - 0.1).abs() < 0.001);
    }

    #[test]
    fn broken_files_are_reported_not_crashed() {
        let path = temp("broken.mp3");
        std::fs::write(&path, b"this is not audio").unwrap();
        assert!(measure(&path).is_err());
        assert!(measure(Path::new("/no/such/file.wav")).is_err());
        // 途中で切れたWAVは、残っている分だけ使う
        let cut = temp("cut.wav");
        write_wav(&cut, 48_000, 2, &sine(440.0, 0.3, 48_000, 1.0));
        let bytes = std::fs::read(&cut).unwrap();
        std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
        assert!(measure(&cut).is_ok_and(|m| m.seconds > 0.2 && m.seconds < 0.3));
    }
}
