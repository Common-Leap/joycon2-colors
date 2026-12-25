//! Finding a controller and opening a `Wire` to it.
use crate::joycon::*;
use btleplug::{
    api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter},
    platform::{Adapter, Manager, Peripheral},
};
use futures::StreamExt;
use std::time::Duration;
use tokio::{
    sync::Mutex,
    time::{Instant, timeout_at},
};
use uuid::Uuid;

const CMD: Uuid = Uuid::from_u128(0x649d4ac9_8eb7_4e6c_af44_1ea54fe5f005);
const RSP: Uuid = Uuid::from_u128(0xc765a961_d9d8_4d36_a20a_5315b111836a);

pub enum Radio {
    /// The lock keeps the tasks from scanning and connecting at once.
    Real(Mutex<Option<Adapter>>),
    #[cfg(any(test, feature = "demo"))]
    Demo(crate::demo::Pads),
}

/// Which controller sent this, if it is in sync mode. Bytes 10 to 15 name a
/// console when the controller is calling that console.
fn advertised(m: &[u8]) -> Option<Kind> {
    (m.len() >= 16 && le16(m, 3) == 0x057E && m[10..16] == [0; 6]).then(|| Kind::from_pid(le16(m, 5)))?
}

impl Radio {
    pub fn real() -> Self {
        Self::Real(Mutex::new(None))
    }

    /// Looks for a controller on the chosen transport and opens a wire if found.
    pub async fn open(&self, kind: Kind, transport: Transport) -> Res<Option<Wire>> {
        let slot = match self {
            Self::Real(slot) => slot,
            #[cfg(any(test, feature = "demo"))]
            Self::Demo(pads) => return pads.open(kind, transport).await,
        };
        if transport == Transport::Usb {
            return crate::usb::open(kind).await;
        }
        let mut slot = slot.lock().await;
        if slot.is_none() {
            let m = Manager::new().await.map_err(lost)?;
            *slot = m.adapters().await.map_err(lost)?.into_iter().next();
        }
        let adapter = slot.as_ref().ok_or_else(|| lost("no adapter"))?;
        let found = find(adapter, kind).await;
        // Connecting while scanning is unreliable.
        let _ = adapter.stop_scan().await;
        match found? {
            Some(p) => connect(adapter, p).await.map(Some),
            None => Ok(None),
        }
    }
}

async fn find(adapter: &Adapter, kind: Kind) -> Res<Option<Peripheral>> {
    let mut events = adapter.events().await.map_err(lost)?;
    adapter.start_scan(ScanFilter::default()).await.map_err(lost)?;
    let end = Instant::now() + Duration::from_secs(4);
    while let Ok(Some(e)) = timeout_at(end, events.next()).await {
        let (CentralEvent::DeviceDiscovered(id)
        | CentralEvent::DeviceUpdated(id)
        | CentralEvent::ManufacturerDataAdvertisement { id, .. }) = e
        else {
            continue;
        };
        let Ok(p) = adapter.peripheral(&id).await else { continue };
        let Ok(Some(info)) = p.properties().await else { continue };
        // BlueZ remembers old devices; only those in range have a signal strength.
        let here = !cfg!(target_os = "linux") || info.rssi.is_some();
        if here && info.manufacturer_data.get(&0x0553).and_then(|m| advertised(m)) == Some(kind) {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
async fn connect(_: &Adapter, p: Peripheral) -> Res<Wire> {
    let address = p.address().into_inner();
    let wire = crate::att::connect(address).await?;
    crate::att::ask_for_speed(&p.address().to_string()).await;
    Ok(wire)
}

/// Windows and macOS: the system's own Bluetooth client.
#[cfg(not(target_os = "linux"))]
async fn connect(adapter: &Adapter, p: Peripheral) -> Res<Wire> {
    use btleplug::api::{ConnectionParameterPreset, WriteType};
    use tokio::{sync::mpsc::unbounded_channel, time::timeout};

    let mut events = adapter.events().await.map_err(lost)?;
    let start = async {
        p.connect().await.map_err(lost)?;
        p.discover_services().await.map_err(lost)?;
        let all = p.characteristics();
        let get = |u| all.iter().find(|c| c.uuid == u).cloned();
        let (Some(cmd), Some(rsp)) = (get(CMD), get(RSP)) else {
            return Err(Fail::Problem("This controller's Bluetooth layout isn't the one the app expects."));
        };
        let notes = p.notifications().await.map_err(lost)?;
        p.subscribe(&rsp).await.map_err(lost)?;
        Ok((cmd, notes))
    };
    let started = timeout(Duration::from_secs(40), start).await.unwrap_or_else(|_| Err(lost("connect timed out")));
    let (cmd, mut notes) = match started {
        Ok(x) => x,
        Err(e) => {
            let _ = p.disconnect().await;
            return Err(e);
        }
    };
    // Windows 11 allows a faster connection. Everything works without it.
    let _ = p.request_connection_parameters(ConnectionParameterPreset::ThroughputOptimized).await;
    let ((out, mut cmds), (tell, wire_notes)) = (unbounded_channel::<Vec<u8>>(), unbounded_channel());
    tokio::spawn(async move {
        loop {
            tokio::select! {
                c = cmds.recv() => match c {
                    Some(c) if p.write(&cmd, &c, WriteType::WithoutResponse).await.is_ok() => {}
                    _ => break,
                },
                n = notes.next() => match n {
                    Some(n) => if n.uuid == RSP { let _ = tell.send(n.value); },
                    None => break,
                },
                e = events.next() => match e {
                    Some(CentralEvent::DeviceDisconnected(id)) if id == p.id() => break,
                    Some(_) => {}
                    None => break,
                },
            }
        }
        let _ = p.disconnect().await;
    });
    Ok(Wire { out, notes: wire_notes, transport: Transport::Ble })
}

#[cfg(target_os = "linux")]
pub fn uuids() -> [(u16, Uuid); 2] {
    [(crate::att::CMD_H, CMD), (crate::att::RSP_H, RSP)]
}

#[cfg(test)]
#[test]
fn advertisements() {
    let mut m = [1, 0, 3, 0x7E, 5, 0x67, 0x20, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(advertised(&m), Some(Kind::Left));
    m[5] = 0x66;
    assert_eq!(advertised(&m), Some(Kind::Right));
    (m[5], m[6]) = (0x69, 0x20);
    assert_eq!(advertised(&m), Some(Kind::Pro));
    m[5] = 0x73;
    assert_eq!(advertised(&m), Some(Kind::GameCube));
    m[12] = 1;
    assert_eq!(advertised(&m), None);
    assert_eq!(advertised(&m[..9]), None);
}
