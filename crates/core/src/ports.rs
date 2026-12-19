use regex::{Regex, RegexBuilder};
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortKind {
    Usb { vid: u16, pid: u16 },
    Bluetooth,
    Pci,
    Unknown,
    Virtual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// System path used to open the port, for example `COM5`.
    pub name: String,
    /// Friendly device name without the trailing `(COM5)` suffix.
    pub description: String,
    pub manufacturer: String,
    pub instance_id: String,
    pub kind: PortKind,
}

impl PortInfo {
    pub fn demo() -> Self {
        Self {
            name: super::DEMO.into(),
            description: "内置模拟回环".into(),
            manufacturer: "RustCOM".into(),
            instance_id: "VIRTUAL_DEMO".into(),
            kind: PortKind::Virtual,
        }
    }

    pub fn type_label(&self) -> &'static str {
        match self.kind {
            PortKind::Usb { .. } => "USB 串口",
            PortKind::Bluetooth => "蓝牙串口",
            PortKind::Pci => "PCI 串口",
            PortKind::Unknown => "类型未知串口",
            PortKind::Virtual => "虚拟串口",
        }
    }

    pub fn detail(&self) -> String {
        let description = self.description.trim();
        if description.is_empty() {
            self.type_label().to_string()
        } else {
            description.to_string()
        }
    }

    /// Espressif USB-Serial/JTAG uses PID 0x1001 and needs its dedicated reset timing.
    pub fn is_usb_serial_jtag(&self) -> bool {
        matches!(self.kind, PortKind::Usb { pid: 0x1001, .. })
    }

    /// Everything a user may reasonably target with a regex: port name,
    /// friendly name, manufacturer, bus type, instance id and USB IDs.
    pub fn filter_text(&self) -> String {
        let ids = match self.kind {
            PortKind::Usb { vid, pid } => {
                format!("VID_{vid:04X} PID_{pid:04X} 0x{vid:04X} 0x{pid:04X}")
            }
            PortKind::Bluetooth => "BTHENUM Bluetooth".into(),
            PortKind::Pci => "PCI".into(),
            PortKind::Unknown => String::new(),
            PortKind::Virtual => "DEMO virtual".into(),
        };
        let type_aliases = match self.kind {
            PortKind::Bluetooth => "蓝牙",
            PortKind::Usb { .. } => "USB",
            _ => "",
        };
        format!(
            "{} {} {} {} {} {} {}",
            self.name,
            self.description,
            self.manufacturer,
            self.instance_id,
            self.type_label(),
            type_aliases,
            ids
        )
    }
}

/// Two optional regex rules. Both are case-insensitive regular expressions.
/// A port must match `include` (if set) and must not match `exclude`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PortFilter {
    pub include: String,
    pub exclude: String,
}

impl Default for PortFilter {
    fn default() -> Self {
        Self {
            include: String::new(),
            // Bluetooth serial ports are often stale/virtual links, not wired UARTs.
            exclude: "蓝牙|Bluetooth|BTHENUM".into(),
        }
    }
}

#[derive(Debug)]
pub struct PortMatcher {
    include: Option<Regex>,
    exclude: Option<Regex>,
}

impl PortFilter {
    pub fn compile(&self) -> Result<PortMatcher, String> {
        fn rule(label: &str, pattern: &str) -> Result<Option<Regex>, String> {
            let pattern = pattern.trim();
            if pattern.is_empty() {
                return Ok(None);
            }
            RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .map(Some)
                .map_err(|e| format!("{label}正则无效：{e}"))
        }
        Ok(PortMatcher {
            include: rule("包含", &self.include)?,
            exclude: rule("排除", &self.exclude)?,
        })
    }
}

impl PortMatcher {
    pub fn matches(&self, port: &PortInfo) -> bool {
        let text = port.filter_text();
        self.include.as_ref().is_none_or(|r| r.is_match(&text))
            && self.exclude.as_ref().is_none_or(|r| !r.is_match(&text))
    }
}

pub fn filter_ports(ports: &[PortInfo], filter: &PortFilter) -> Result<Vec<PortInfo>, String> {
    let matcher = filter.compile()?;
    Ok(ports
        .iter()
        .filter(|port| matcher.matches(port))
        .cloned()
        .collect())
}

pub(super) fn lookup(name: &str) -> Option<PortInfo> {
    ports()
        .ok()?
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
}

pub fn ports() -> Result<Vec<PortInfo>, String> {
    let mut extras = platform_metadata();
    let mut result: Vec<PortInfo> = tokio_serial::available_ports()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|native| {
            let extra = extras.remove(&native.port_name).unwrap_or_default();
            native_info(native, extra)
        })
        .collect();
    result.sort_by(|a, b| natural_order(&a.name, &b.name));
    result.dedup_by(|a, b| a.name == b.name);
    Ok(result)
}

fn clean_description(raw: &str, name: &str) -> String {
    let raw = raw.trim();
    let suffix = format!("({name})");
    raw.strip_suffix(&suffix)
        .unwrap_or(raw)
        .trim_end()
        .to_string()
}

fn natural_order(a: &str, b: &str) -> Ordering {
    let (prefix_a, num_a) = split_number(a);
    let (prefix_b, num_b) = split_number(b);
    prefix_a.cmp(prefix_b).then_with(|| match (num_a, num_b) {
        (Some(a), Some(b)) => a.cmp(&b),
        _ => a.cmp(b),
    })
}

fn split_number(name: &str) -> (&str, Option<u32>) {
    let split = name
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(name.len());
    let (head, tail) = name.split_at(split);
    (head, tail.parse().ok())
}

fn native_info(native: tokio_serial::SerialPortInfo, extra: ExtraMetadata) -> Option<PortInfo> {
    if native.port_name.starts_with("LPT") {
        return None;
    }
    let mut description = String::new();
    let mut manufacturer = String::new();
    let mut instance_id = extra.instance_id;
    let mut kind = if instance_id.to_ascii_uppercase().starts_with("BTHENUM") {
        PortKind::Bluetooth
    } else if instance_id.to_ascii_uppercase().starts_with("PCI") {
        PortKind::Pci
    } else {
        PortKind::Unknown
    };
    match native.port_type {
        tokio_serial::SerialPortType::UsbPort(usb) => {
            kind = PortKind::Usb {
                vid: usb.vid,
                pid: usb.pid,
            };
            description = usb
                .product
                .as_deref()
                .map(|p| clean_description(p, &native.port_name))
                .unwrap_or_default();
            manufacturer = usb.manufacturer.unwrap_or_default().trim().to_string();
            if instance_id.is_empty() {
                instance_id = format!("USB VID_{:04X} PID_{:04X}", usb.vid, usb.pid);
            }
        }
        tokio_serial::SerialPortType::BluetoothPort => {
            kind = PortKind::Bluetooth;
            description = "Bluetooth".into();
        }
        tokio_serial::SerialPortType::PciPort => kind = PortKind::Pci,
        tokio_serial::SerialPortType::Unknown => {}
    }
    if description.is_empty() {
        description = clean_description(&extra.friendly_name, &native.port_name);
    }
    if manufacturer.is_empty() {
        manufacturer = extra.manufacturer.trim().to_string();
    }
    let lower = format!("{} {} {}", description, manufacturer, instance_id).to_ascii_lowercase();
    if matches!(kind, PortKind::Unknown)
        && (lower.contains("bthenum")
            || lower.contains("bluetooth")
            || description.contains("蓝牙"))
    {
        kind = PortKind::Bluetooth;
    }
    Some(PortInfo {
        name: native.port_name,
        description,
        manufacturer,
        instance_id,
        kind,
    })
}

#[derive(Default, Clone)]
pub(crate) struct ExtraMetadata {
    friendly_name: String,
    manufacturer: String,
    instance_id: String,
}

use std::collections::HashMap;

#[cfg(not(windows))]
fn platform_metadata() -> HashMap<String, ExtraMetadata> {
    HashMap::new()
}

#[cfg(windows)]
fn platform_metadata() -> HashMap<String, ExtraMetadata> {
    windows_metadata::read_port_metadata()
}

#[cfg(windows)]
mod windows_metadata {
    use super::ExtraMetadata;
    use std::{collections::HashMap, mem::size_of, ptr};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DICS_FLAG_GLOBAL, DIGCF_PRESENT, DIREG_DEV, HDEVINFO, SP_DEVINFO_DATA, SPDRP_FRIENDLYNAME,
        SPDRP_HARDWAREID, SPDRP_MFG, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
        SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
        SetupDiOpenDevRegKey,
    };
    use windows_sys::Win32::Foundation::{FALSE, INVALID_HANDLE_VALUE, MAX_PATH};
    use windows_sys::Win32::System::Registry::{KEY_READ, REG_SZ, RegCloseKey, RegQueryValueExW};
    use windows_sys::core::GUID;

    // Ports (COM & LPT) setup class.
    const PORTS_CLASS: GUID = GUID {
        data1: 0x4d36e978,
        data2: 0xe325,
        data3: 0x11ce,
        data4: [0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18],
    };

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }

    fn text_from_utf16(buf: &[u16], units: usize) -> String {
        String::from_utf16_lossy(&buf[..units.min(buf.len())])
            .trim_end_matches('\0')
            .to_string()
    }

    pub fn read_port_metadata() -> HashMap<String, ExtraMetadata> {
        let mut result = HashMap::new();
        let set: HDEVINFO =
            unsafe { SetupDiGetClassDevsW(&PORTS_CLASS, ptr::null(), 0, DIGCF_PRESENT) };
        if set == INVALID_HANDLE_VALUE || set == 0 {
            return result;
        }
        let mut index = 0u32;
        loop {
            let mut info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ClassGuid: GUID::from_u128(0),
                DevInst: 0,
                Reserved: 0,
            };
            if unsafe { SetupDiEnumDeviceInfo(set, index, &mut info) } == FALSE {
                break;
            }
            index += 1;
            let Some(port_name) = port_name(set, &info) else {
                continue;
            };
            if !port_name.starts_with("COM") {
                continue;
            }
            let friendly_name = property(set, &info, SPDRP_FRIENDLYNAME).unwrap_or_default();
            let manufacturer = property(set, &info, SPDRP_MFG)
                .map(|raw| raw.rsplit(';').next().unwrap_or("").trim().to_string())
                .unwrap_or_default();
            let instance_id = instance_id(set, &info);
            if friendly_name.is_empty() && manufacturer.is_empty() && instance_id.is_empty() {
                continue;
            }
            result.insert(
                port_name,
                ExtraMetadata {
                    friendly_name,
                    manufacturer,
                    instance_id,
                },
            );
        }
        unsafe { SetupDiDestroyDeviceInfoList(set) };
        result
    }

    fn port_name(set: HDEVINFO, info: &SP_DEVINFO_DATA) -> Option<String> {
        let key =
            unsafe { SetupDiOpenDevRegKey(set, info, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ) };
        if key == INVALID_HANDLE_VALUE || key == 0 {
            return None;
        }
        let value_name = wide("PortName");
        let mut buf = [0u16; MAX_PATH as usize];
        let mut bytes = (buf.len() * 2) as u32;
        let mut reg_type = 0u32;
        let result = unsafe {
            RegQueryValueExW(
                key,
                value_name.as_ptr(),
                ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut bytes,
            )
        };
        unsafe { RegCloseKey(key) };
        if result != 0 || reg_type != REG_SZ || !bytes.is_multiple_of(2) {
            return None;
        }
        let name = text_from_utf16(&buf, bytes as usize / 2);
        (!name.is_empty()).then_some(name)
    }

    fn property(set: HDEVINFO, info: &SP_DEVINFO_DATA, id: u32) -> Option<String> {
        let mut buf = [0u16; 512];
        let mut reg_type = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                set,
                info,
                id,
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                (buf.len() * 2) as u32,
                ptr::null_mut(),
            )
        };
        if ok == FALSE || reg_type != REG_SZ {
            return None;
        }
        let value = text_from_utf16(&buf, buf.len());
        (!value.is_empty()).then_some(value)
    }

    fn instance_id(set: HDEVINFO, info: &SP_DEVINFO_DATA) -> String {
        let mut buf = [0u16; 512];
        let mut required = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(
                set,
                info,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut required,
            )
        };
        if ok != FALSE {
            text_from_utf16(&buf, required as usize)
        } else {
            property(set, info, SPDRP_HARDWAREID).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ports() -> Vec<PortInfo> {
        vec![
            PortInfo {
                name: "COM7".into(),
                description: "USB-Enhanced-SERIAL CH343".into(),
                manufacturer: "wch.cn".into(),
                instance_id: "USB\\VID_1A86&PID_55D3\\56D0008597".into(),
                kind: PortKind::Usb {
                    vid: 0x1a86,
                    pid: 0x55d3,
                },
            },
            PortInfo {
                name: "COM36".into(),
                description: "蓝牙链接上的标准串行".into(),
                manufacturer: "Microsoft".into(),
                instance_id: "BTHENUM\\{00001101-0000-1000-8000-00805F9B34FB}".into(),
                kind: PortKind::Bluetooth,
            },
            PortInfo::demo(),
        ]
    }

    #[test]
    fn default_filter_excludes_bluetooth_but_keeps_real_and_demo_ports() {
        let ports = sample_ports();
        let visible = filter_ports(&ports, &PortFilter::default()).unwrap();
        assert_eq!(
            visible.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["COM7", "模拟回环"]
        );
    }

    #[test]
    fn regex_include_and_exclude_match_metadata_not_only_com_names() {
        let ports = sample_ports();
        let only_wch = PortFilter {
            include: "wch".into(),
            exclude: String::new(),
        };
        assert_eq!(
            filter_ports(&ports, &only_wch)
                .unwrap()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["COM7"]
        );
        let usb_id = PortFilter {
            include: "VID_1A86".into(),
            exclude: String::new(),
        };
        assert_eq!(filter_ports(&ports, &usb_id).unwrap()[0].name, "COM7");
        let chip = PortFilter {
            include: "CH34[03]".into(),
            exclude: String::new(),
        };
        assert_eq!(
            filter_ports(&ports, &chip).unwrap()[0].description,
            "USB-Enhanced-SERIAL CH343"
        );
        let no_demo = PortFilter {
            include: "WCH|模拟".into(),
            exclude: "模拟回环".into(),
        };
        assert_eq!(
            filter_ports(&ports, &no_demo)
                .unwrap()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["COM7"]
        );
        let only_bluetooth = PortFilter {
            include: "蓝牙".into(),
            exclude: String::new(),
        };
        assert_eq!(
            filter_ports(&ports, &only_bluetooth).unwrap()[0].name,
            "COM36"
        );
        let none = PortFilter {
            include: "CH343".into(),
            exclude: "wch\\.cn".into(),
        };
        assert!(filter_ports(&ports, &none).unwrap().is_empty());
    }

    #[test]
    fn invalid_regular_expression_reports_which_rule_failed() {
        let bad_include = PortFilter {
            include: "(".into(),
            exclude: String::new(),
        };
        assert!(bad_include.compile().unwrap_err().contains("包含正则无效"));
        let bad_exclude = PortFilter {
            include: String::new(),
            exclude: "[".into(),
        };
        assert!(bad_exclude.compile().unwrap_err().contains("排除正则无效"));
    }

    #[test]
    fn type_vendor_and_instance_text_are_searchable() {
        let wch = &sample_ports()[0];
        let text = wch.filter_text();
        assert!(text.contains("USB-Enhanced-SERIAL CH343"));
        assert!(text.contains("wch.cn"));
        assert!(text.contains("VID_1A86"));
        assert!(text.contains("USB"));
        let bluetooth = &sample_ports()[1];
        assert!(bluetooth.filter_text().contains("蓝牙"));
        assert!(bluetooth.filter_text().contains("BTHENUM"));
    }
}
