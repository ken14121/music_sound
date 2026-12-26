use wasapi::{Device, DeviceEnumerator, Direction, Role, SessionState};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::CLSCTX_ALL;

use crate::{Context, Result};

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub interface: String,
}

impl DeviceInfo {
    fn new(device: &Device) -> Result<Self> {
        Ok(Self {
            id: device.get_id().context("機器の番号を取得できません")?,
            name: device.get_friendlyname().unwrap_or_default(),
            interface: device.get_interface_friendlyname().unwrap_or_default(),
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
    /// Windowsの音量メーターが示す現在のピーク
    pub peak: f32,
    pub endpoint: String,
}

/// 全再生機器の音声セッション。システム音(番号0)は除く。
pub fn sessions() -> Result<Vec<Session>> {
    let devices = DeviceEnumerator::new()
        .and_then(|e| e.get_device_collection(Direction::Render))
        .context("音声機器の一覧を取得できません")?;
    let mut sessions = Vec::new();
    for device in &devices {
        // 調べている間に機器や音が消えることがあるので、失敗したものは飛ばす
        let Ok(device) = device else { continue };
        let endpoint = device.get_friendlyname().unwrap_or_default();
        let Ok(list) = device
            .get_iaudiosessionmanager()
            .and_then(|m| m.get_audiosessionenumerator())
        else {
            continue;
        };
        for session in &list {
            let Ok(session) = session else { continue };
            let pid = session.get_process_id().unwrap_or(0);
            if pid == 0 {
                continue;
            }
            sessions.push(Session {
                pid,
                active: matches!(session.get_state(), Ok(SessionState::Active)),
                peak: session
                    .get_audiometerinformation()
                    .and_then(|m| m.get_peak_value())
                    .unwrap_or(0.0),
                endpoint: endpoint.clone(),
            });
        }
    }
    Ok(sessions)
}
