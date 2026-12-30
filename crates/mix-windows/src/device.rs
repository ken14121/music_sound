use wasapi::{Device, DeviceEnumerator, Direction, Role};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionControl2, IAudioSessionEnumerator, IAudioSessionManager2,
    ISimpleAudioVolume,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::Interface;

use crate::{Context, Result};

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub interface: String,
    /// Windowsの設定での形式(Hz)。48000以外だと変換が入る
    pub sample_rate: Option<u32>,
}

impl DeviceInfo {
    fn new(device: &Device) -> Result<Self> {
        Ok(Self {
            id: device.get_id().context("機器の番号を取得できません")?,
            name: device.get_friendlyname().unwrap_or_default(),
            interface: device.get_interface_friendlyname().unwrap_or_default(),
            sample_rate: device
                .get_device_format()
                .ok()
                .map(|f| f.get_samplespersec()),
        })
    }

    /// 利用者が名前を変えていても分かるよう、ドライバー側の名前も見る。
    pub fn is_virtual_cable(&self) -> bool {
        self.interface.contains("VB-Audio") || self.name.contains("VB-Audio")
    }
}

/// 呼び出したスレッドでCOMを使えるようにする。
pub fn init_com() -> Result<()> {
    wasapi::initialize_mta()
        .ok()
        .context("COMを初期化できません")
}

pub fn list(direction: Direction) -> Result<Vec<DeviceInfo>> {
    let devices = DeviceEnumerator::new()
        .and_then(|e| e.get_device_collection(direction))
        .context("音声機器の一覧を取得できません")?;
    let mut infos = Vec::new();
    for device in &devices {
        infos.push(DeviceInfo::new(&device.context("音声機器を開けません")?)?);
    }
    Ok(infos)
}

pub fn default(direction: Direction, role: Role) -> Result<DeviceInfo> {
    let device = DeviceEnumerator::new()
        .and_then(|e| e.get_default_device_for_role(direction, role))
        .context("既定の音声機器がありません")?;
    DeviceInfo::new(&device)
}

pub(crate) fn open(id: &str) -> Result<Device> {
    DeviceEnumerator::new()
        .and_then(|e| e.get_device(id))
        .context("音声機器が見つかりません")
}

/// VB-CABLEの (入力側, 出力側)。`names` を渡すと名前の一部で探す(動作確認用)。
pub fn find_cable(names: Option<(&str, &str)>) -> Result<(DeviceInfo, DeviceInfo)> {
    let find = |direction, usual: &str, custom: Option<&str>| -> Result<DeviceInfo> {
        let mut candidates: Vec<_> = list(direction)?
            .into_iter()
            .filter(|d| match custom {
                Some(part) => d.name.contains(part),
                None => d.is_virtual_cable(),
            })
            .collect();
        // 16ch版の端子などがあるため、標準の名前を優先する
        candidates.sort_by_key(|d| !d.name.starts_with(usual));
        candidates.into_iter().next().ok_or_else(|| {
            format!(
                "仮想ケーブル({usual})が見つかりません。VB-CABLEを公式サイト https://vb-audio.com/Cable/ から導入し、PCを再起動してください"
            )
        })
    };
    Ok((
        find(Direction::Render, "CABLE Input", names.map(|n| n.0))?,
        find(Direction::Capture, "CABLE Output", names.map(|n| n.1))?,
    ))
}

/// Windows側の (音量 0〜1, ミュート)
pub fn endpoint_volume(id: &str) -> Result<(f32, bool)> {
    let device = open(id)?;
    unsafe {
        let volume: IAudioEndpointVolume = device
            .as_immdevice()
            .Activate(CLSCTX_ALL, None)
            .context("音量を取得できません")?;
        Ok((
            volume
                .GetMasterVolumeLevelScalar()
                .context("音量を取得できません")?,
            volume
                .GetMute()
                .context("ミュートを取得できません")?
                .as_bool(),
        ))
    }
}

pub struct Session {
    pub pid: u32,
    pub active: bool,
    /// Windowsの音量メーターが示す現在のピーク。音量ミキサーの設定は反映されない
    pub peak: f32,
    /// 音量ミキサーの音量(0〜1)。ミュート中は0
    pub mixer_level: f32,
    pub endpoint: String,
    /// 鳴らしている機器そのものがミュートされている
    pub endpoint_muted: bool,
}

/// 全再生機器の音声セッション。システム音(番号0)は除く。
pub fn sessions() -> Result<Vec<Session>> {
    let devices = DeviceEnumerator::new()
        .and_then(|e| e.get_device_collection(Direction::Render))
        .context("音声機器の一覧を取得できません")?;
    let mut sessions = Vec::new();
    // 調べている間に機器や音が消えることがあるので、失敗したものは飛ばす。
    // ただし1つも読めなければ、監視が働いていないと分かるようにエラーにする
    let mut failure = None;
    for device in &devices {
        let Ok(device) = device else { continue };
        let endpoint = device.get_friendlyname().unwrap_or_default();
        let muted = device
            .get_id()
            .ok()
            .and_then(|id| endpoint_volume(&id).ok())
            .is_some_and(|(_, muted)| muted);
        let list = unsafe {
            device
                .as_immdevice()
                .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                .and_then(|manager| manager.GetSessionEnumerator())
        };
        let list = match list {
            Ok(list) => list,
            Err(error) => {
                failure = Some(error);
                continue;
            }
        };
        for index in 0..unsafe { list.GetCount() }.unwrap_or(0) {
            match unsafe { read_session(&list, index, &endpoint, muted) } {
                Ok(session) if session.pid != 0 => sessions.push(session),
                Ok(_) => {}
                Err(error) => failure = Some(error),
            }
        }
    }
    match failure {
        Some(error) if sessions.is_empty() => {
            Err(error).context("アプリごとの音量を読み取れません")
        }
        _ => Ok(sessions),
    }
}

unsafe fn read_session(
    list: &IAudioSessionEnumerator,
    index: i32,
    endpoint: &str,
    endpoint_muted: bool,
) -> windows::core::Result<Session> {
    unsafe {
        let control = list.GetSession(index)?;
        let volume: ISimpleAudioVolume = control.cast()?;
        Ok(Session {
            pid: control.cast::<IAudioSessionControl2>()?.GetProcessId()?,
            active: control.GetState()? == AudioSessionStateActive,
            peak: control.cast::<IAudioMeterInformation>()?.GetPeakValue()?,
            mixer_level: if volume.GetMute()?.as_bool() {
                0.0
            } else {
                volume.GetMasterVolume()?
            },
            endpoint: endpoint.to_string(),
            endpoint_muted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::{RenderStats, render};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    /// 再生機器のないPC(CIなど)では何も確かめずに終わる。
    /// Wineは音声セッションの一覧に対応していないため失敗する。実機で確かめること。
    #[test]
    fn own_session_is_listed_with_its_mixer_level() {
        init_com().unwrap();
        let Ok(output) = default(Direction::Render, Role::Console) else {
            eprintln!("再生機器がないため省略");
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let player = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                render(&output.id, 20, 240, &RenderStats::default(), &stop, |out| {
                    out.fill(0.0)
                })
            })
        };
        std::thread::sleep(std::time::Duration::from_secs(1));
        let sessions = sessions().unwrap();
        stop.store(true, Relaxed);
        player.join().unwrap().unwrap();

        let own = sessions
            .iter()
            .find(|s| s.pid == std::process::id())
            .expect("自分の音声セッションが見つからない");
        assert!(own.active);
        assert!((0.0..=1.0).contains(&own.mixer_level));
    }
}
