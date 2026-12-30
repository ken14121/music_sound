use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use mix_core::{CHANNELS, SAMPLE_RATE};
use rtrb::{Consumer, RingBuffer};
use serde::{Deserialize, Serialize};

use crate::decode::ClipDecoder;

/// 再生中に同じ効果音のキーを押したときの動作
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    #[default]
    Restart,
    Overlap,
    Stop,
}

/// エンジンに登録する効果音
#[derive(Clone, Debug, PartialEq)]
pub struct SfxSource {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    /// 追加時に測った大きさ
    pub lufs: f32,
    /// 大きさをそろえる。オフならファイルのままの大きさで鳴らす
    pub normalize: bool,
    /// 音ごとの調整
    pub gain_db: f32,
    pub repeat: Repeat,
}

impl SfxSource {
    /// そろえる先の大きさ
    pub const TARGET_LUFS: f32 = -18.0;
    const MAX_BOOST_DB: f32 = 12.0;

    pub(crate) fn clip_gain_db(&self) -> f32 {
        let normalize = if self.normalize {
            (Self::TARGET_LUFS - self.lufs).clamp(-40.0, Self::MAX_BOOST_DB)
        } else {
            0.0
        };
        normalize + self.gain_db.clamp(-40.0, 12.0)
    }
}

/// すぐ鳴らせるように読み込んだ効果音
pub struct Clip {
    pub source: SfxSource,
    pub(crate) key: u64,
    head: Arc<Vec<f32>>,
    /// `head` に全部入っている
    complete: bool,
}

impl Clip {
    /// この長さまでは全部をメモリに置く
    const FULL_SECONDS: usize = 30;
    /// 長い音は、先頭のこの長さだけを置く
    const HEAD_SECONDS: usize = 2;
    /// 先読みの量
    const STREAM_SECONDS: usize = 4;

    pub fn load(source: SfxSource, key: u64) -> Result<Self, String> {
        let full = Self::FULL_SECONDS * SAMPLE_RATE as usize * CHANNELS;
        let mut decoder = ClipDecoder::open(&source.path)?;
        let mut head = Vec::new();
        let mut complete = false;
        while head.len() <= full {
            if !decoder.read(&mut head)? {
                complete = true;
                break;
            }
        }
        if !complete {
            head.truncate(Self::HEAD_SECONDS * SAMPLE_RATE as usize * CHANNELS);
        }
        head.shrink_to_fit();
        if head.is_empty() {
            return Err("音声が入っていません".into());
        }
        Ok(Self {
            source,
            key,
            head: Arc::new(head),
            complete,
        })
    }

    /// 再生を1つ始める準備をする。長い音は、続きを読むスレッドも始める。
    pub(crate) fn start(&self, instance: u64) -> Voice {
        let clip_gain_db = self.source.clip_gain_db();
        Voice {
            instance,
            key: self.key,
            head: self.head.clone(),
            position: 0,
            stream: (!self.complete).then(|| Stream::open(&self.source.path, self.head.len())),
            gain: mix_core::db_to_gain(clip_gain_db),
            lufs: self.source.lufs + clip_gain_db,
            fade: 1.0,
            fading: false,
        }
    }
}

/// 長い音の続きを読むスレッドとの受け渡し
struct Stream {
    consumer: Consumer<f32>,
    finished: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Stream {
    fn open(path: &Path, skip: usize) -> Self {
        let capacity = Clip::STREAM_SECONDS * SAMPLE_RATE as usize * CHANNELS;
        let (mut producer, consumer) = RingBuffer::new(capacity);
        let finished = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let path = path.to_owned();
        let flags = (finished.clone(), stop.clone());
        std::thread::spawn(move || {
            let (finished, stop) = flags;
            let mut skip = skip;
            let mut chunk = Vec::new();
            if let Ok(mut decoder) = ClipDecoder::open(&path) {
                let mut more = true;
                while more && !stop.load(Relaxed) {
                    chunk.clear();
                    more = decoder.read(&mut chunk).unwrap_or(false);
                    let skipped = skip.min(chunk.len());
                    skip -= skipped;
                    let mut rest = &chunk[skipped..];
                    while !rest.is_empty() && !stop.load(Relaxed) {
                        let room = producer.slots().min(rest.len()) / CHANNELS * CHANNELS;
                        if room == 0 {
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                        if let Ok(slot) = producer.write_chunk_uninit(room) {
                            slot.fill_from_iter(rest[..room].iter().copied());
                        }
                        rest = &rest[room..];
                    }
                }
            }
            finished.store(true, Relaxed);
        });
        Self {
            consumer,
            finished,
            stop,
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// 再生中の効果音1つ
pub struct Voice {
    pub(crate) instance: u64,
    pub(crate) key: u64,
    head: Arc<Vec<f32>>,
    position: usize,
    stream: Option<Stream>,
    gain: f32,
    /// `gain` を掛けた後の大きさ
    lufs: f32,
    fade: f32,
    fading: bool,
}

impl Voice {
    /// 止めるときのフェード(20ms)
    const FADE_STEP: f32 = 1000.0 / (20.0 * SAMPLE_RATE as f32);

    pub(crate) fn fade_out(&mut self) {
        self.fading = true;
    }

    pub(crate) fn is_fading(&self) -> bool {
        self.fading
    }

    /// 相手用の音量。上限(LUFS)を超えないように下げる。
    pub(crate) fn friends_gain(&self, gain: f32, cap_lufs: f32) -> f32 {
        let level = self.lufs + mix_core::gain_to_db(gain);
        gain * mix_core::db_to_gain((cap_lufs - level).min(0.0))
    }

    /// 相手用と自分用に、それぞれの音量で足し込む。鳴り終わったら `false` を返す。
    pub(crate) fn mix_into(
        &mut self,
        friends: &mut [f32],
        own: &mut [f32],
        friends_gain: f32,
        own_gain: f32,
    ) -> bool {
        for (friends, own) in friends
            .chunks_exact_mut(CHANNELS)
            .zip(own.chunks_exact_mut(CHANNELS))
        {
            let mut frame = [0.0; CHANNELS];
            if let Some(head) = self.head.get(self.position..self.position + CHANNELS) {
                frame.copy_from_slice(head);
                self.position += CHANNELS;
            } else {
                let Some(stream) = &mut self.stream else {
                    return false;
                };
                // 先に「終わったか」を見る。逆だと、最後に届いた分を捨てることがある
                let finished = stream.finished.load(Relaxed);
                match stream.consumer.read_chunk(CHANNELS) {
                    Ok(chunk) => {
                        for (to, from) in frame.iter_mut().zip(chunk) {
                            *to = from;
                        }
                    }
                    Err(_) if finished => return false,
                    // 読み込みが間に合わない。無音にして待つ
                    Err(_) => {}
                }
            }
            if self.fading {
                self.fade -= Self::FADE_STEP;
                if self.fade <= 0.0 {
                    return false;
                }
            }
            for ((friends, own), sample) in friends.iter_mut().zip(own).zip(frame) {
                let sample = sample * self.gain * self.fade;
                *friends += sample * friends_gain;
                *own += sample * own_gain;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::{sine, temp, write_wav};

    fn source(name: &str, seconds: f64) -> SfxSource {
        let path = temp(name);
        write_wav(&path, 48_000, 1, &sine(440.0, 0.5, 48_000, seconds));
        SfxSource {
            id: name.into(),
            name: name.into(),
            path,
            lufs: -9.0,
            normalize: false,
            gain_db: 0.0,
            repeat: Repeat::Restart,
        }
    }

    #[test]
    fn long_sound_is_streamed_without_a_seam() {
        let source = source("long-sfx.wav", 35.0);
        let clip = Clip::load(source.clone(), 1).unwrap();
        assert!(!clip.complete);
        assert_eq!(clip.head.len(), 2 * 48_000 * 2);
        let mut voice = clip.start(1);
        // 実際の再生と同じく、続きが届くまでに先頭の2秒がある
        std::thread::sleep(Duration::from_millis(300));
        let mut out = Vec::new();
        loop {
            let (mut friends, mut own) = ([0.0; 480], [0.0; 480]);
            let alive = voice.mix_into(&mut friends, &mut own, 1.0, 0.5);
            out.extend(friends.chunks_exact(2).map(|f| f[0]));
            if !alive {
                break;
            }
            // 実時間の約100倍で進める。読み込みが追いつく速さ
            std::thread::sleep(Duration::from_micros(50));
        }
        let expected = sine(440.0, 0.5, 48_000, 35.0);
        assert!((out.len() as i64 - expected.len() as i64).abs() < 480);
        let error = out
            .iter()
            .zip(&expected)
            .fold(0f32, |e, (a, b)| e.max((a - b).abs()));
        assert!(error < 1e-3, "つなぎ目の誤差 {error}");
    }

    #[test]
    fn volume_is_normalized_with_a_boost_limit_and_capped_for_friends() {
        let mut s = source("gain.wav", 0.1);
        s.normalize = true;
        assert_eq!(s.clip_gain_db(), -9.0);
        s.lufs = -50.0;
        assert_eq!(s.clip_gain_db(), 12.0);

        s.lufs = -9.0;
        let voice = Clip::load(s, 1).unwrap().start(1); // -18LUFSにそろう
        assert!((voice.friends_gain(1.0, -16.0) - 1.0).abs() < 1e-4);
        let capped = mix_core::gain_to_db(voice.friends_gain(1.0, -26.0));
        assert!((capped + 8.0).abs() < 0.01, "{capped}");
        assert_eq!(voice.friends_gain(0.0, -26.0), 0.0);
    }
}
