use rustcom_plugin_host::Host;
use std::{
    fs,
    time::{Duration, Instant},
};
const ID: &str = "rustcom.crc16";
fn result(host: &mut Host) -> Result<String, String> {
    let start = Instant::now();
    loop {
        if let Some((id, r)) = host.poll() {
            assert_eq!(id, ID);
            return r;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn standalone_crc_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("CRC 工具");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("plugin.json"), include_str!("../plugin.json")).unwrap();
    let exe = source.join("rustcom-crc16.exe");
    fs::copy(env!("CARGO_BIN_EXE_rustcom-crc16"), &exe).unwrap();
    let mut host = Host::at(&tmp).unwrap();
    assert!(host.list().is_empty());
    host.import(&source).unwrap();
    assert!(host.import(&source).is_err());
    assert!(host.invoke(ID, "crc16", "00").is_err());
    host.set_enabled(ID, true).unwrap();
    drop(host);
    let mut host = Host::at(&tmp).unwrap();
    assert!(host.list()[0].enabled);
    assert!(host.running().is_none());
    assert!(host.invoke(ID, "serial.write", "00").is_err());
    assert!(host.invoke(ID, "crc16", &"A".repeat(8193)).is_err());
    host.invoke(ID, "crc16", "01 03 00 00 00 0A").unwrap();
    assert_eq!(
        result(&mut host).unwrap(),
        "6 B  ·  CRC 0xCDC5  ·  发送顺序 C5 CD"
    );
    host.invoke(ID, "crc16", "xy").unwrap();
    assert!(result(&mut host).unwrap_err().contains("invalid_hex"));
    host.invoke(ID, "crc16", "313233343536373839").unwrap();
    assert!(result(&mut host).unwrap().contains("0x4B37"));
    fs::write(&exe, "changed").unwrap();
    host.invoke(ID, "crc16", "00").unwrap();
    assert!(result(&mut host).unwrap_err().contains("文件已改变"));
    host.remove(ID).unwrap();
    assert!(exe.exists());
    assert!(Host::at(&tmp).unwrap().list().is_empty());
}
