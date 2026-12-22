//! Detects CPU, RAM and GPUs so the app can recommend an engine build and models.

use serde::Serialize;
use sysinfo::System;

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub name: String,
    pub vendor: Vendor,
    /// Dedicated video memory. Integrated GPUs have little or none and use system RAM instead.
    pub vram_gb: f64,
    pub integrated: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub cpu_name: String,
    pub cpu_cores: usize,
    pub ram_gb: f64,
    pub avx2: bool,
    pub gpus: Vec<Gpu>,
}

impl Hardware {
    /// The GPU worth using: the discrete one with the most memory, else an integrated one.
    pub fn best_gpu(&self) -> Option<&Gpu> {
        let usable = |g: &&Gpu| g.vendor != Vendor::Other;
        self.gpus
            .iter()
            .filter(usable)
            .filter(|g| !g.integrated)
            .max_by(|a, b| a.vram_gb.total_cmp(&b.vram_gb))
            .or_else(|| self.gpus.iter().filter(usable).next())
    }
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

pub fn detect() -> Hardware {
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpu_name = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_else(|| "Unknown CPU".into());

    Hardware {
        cpu_name,
        cpu_cores: System::physical_core_count().unwrap_or(sys.cpus().len()),
        ram_gb: round1(sys.total_memory() as f64 / GB),
        avx2: has_avx2(),
        gpus: detect_gpus(),
    }
}

/// RAM free right now (GB), measured fresh each time.
pub fn available_ram_gb() -> f64 {
    let mut sys = System::new();
    sys.refresh_memory();
    sys.available_memory() as f64 / GB
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

#[cfg(target_arch = "x86_64")]
fn has_avx2() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
}
#[cfg(not(target_arch = "x86_64"))]
fn has_avx2() -> bool {
    false
}

fn vendor_from_id(id: u32) -> Vendor {
    match id {
        0x10DE => Vendor::Nvidia,
        0x1002 | 0x1022 => Vendor::Amd,
        0x8086 => Vendor::Intel,
        _ => Vendor::Other,
    }
}

/// Uses DXGI (the DirectX adapter list): it only lists GPUs that are present and reports
/// memory sizes correctly (WMI caps them at 4 GB).
#[cfg(windows)]
fn detect_gpus() -> Vec<Gpu> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };

    let mut gpus = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return gpus;
    };
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue; // "Microsoft Basic Render Driver"
        }
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(128);
        let name = String::from_utf16_lossy(&desc.Description[..len]).trim().to_string();
        let vendor = vendor_from_id(desc.VendorId);
        let vram_gb = round1(desc.DedicatedVideoMemory as f64 / GB);
        // NVIDIA has no integrated GPUs on Windows PCs; Intel/AMD iGPUs reserve < 2 GB.
        let integrated = vendor != Vendor::Nvidia && vram_gb < 2.0;
        if gpus.iter().any(|g: &Gpu| g.name == name) {
            continue;
        }
        gpus.push(Gpu { name, vendor, vram_gb, integrated });
    }
    gpus
}

#[cfg(target_os = "linux")]
fn detect_gpus() -> Vec<Gpu> {
    let names = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"].iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut found = gpus_in(std::path::Path::new("/sys/bus/pci/devices"), &names);
    // NVIDIA's own tool knows each card's memory exactly.
    if found.iter().any(|(_, g)| g.vendor == Vendor::Nvidia) {
        for (address, gb) in nvidia_memory_gb() {
            // (The tool writes a longer form of the same address.)
            if let Some((_, g)) = found.iter_mut().find(|(a, g)| g.vendor == Vendor::Nvidia && address.ends_with(&a.to_lowercase())) {
                g.vram_gb = gb;
            }
        }
    }
    let mut gpus: Vec<Gpu> = Vec::new();
    for (_, g) in found {
        if !gpus.iter().any(|have| have.name == g.name) {
            gpus.push(g);
        }
    }
    gpus
}

/// Each NVIDIA card's address and memory (GB), from `nvidia-smi` when the driver's own tool is
/// installed. Waited for a few seconds only: a broken driver must not keep Locruss from starting.
#[cfg(target_os = "linux")]
fn nvidia_memory_gb() -> Vec<(String, f64)> {
    use std::process::{Command, Stdio};
    let Some(tool) = ["/usr/bin/nvidia-smi", "/usr/local/bin/nvidia-smi", "/bin/nvidia-smi"].iter().map(std::path::Path::new).find(|p| p.is_file()) else { return Vec::new() };
    let Ok(mut child) = Command::new(tool).args(["--query-gpu=pci.bus_id,memory.total", "--format=csv,noheader,nounits"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        return Vec::new();
    };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < std::time::Duration::from_secs(4) => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut out, &mut text);
    }
    text.lines()
        .filter_map(|l| {
            let (address, mib) = l.split_once(',')?;
            Some((address.trim().to_lowercase(), round1(mib.trim().parse::<f64>().ok()? / 1024.0)))
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn detect_gpus() -> Vec<Gpu> {
    Vec::new()
}

/// The graphics cards among the devices Linux lists (`/sys/bus/pci/devices`), each with its
/// address, named from the system's list of devices (`pci.ids`).
/// - Memory: what the driver says (AMD); otherwise unknown here (0).
/// - Built into the processor: an Intel card at the address Intel's built-in graphics always
///   have; any other card that is not NVIDIA's and has less than 2 GB of its own.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn gpus_in(devices: &std::path::Path, names: &str) -> Vec<(String, Gpu)> {
    let mut all: Vec<_> = std::fs::read_dir(devices).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    let mut gpus = Vec::new();
    for dev in all {
        let Some(address) = dev.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        let hex = |file: &str| std::fs::read_to_string(dev.join(file)).ok().and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok());
        // Display adapters only (class 03).
        if hex("class").is_none_or(|c| c >> 16 != 0x03) {
            continue;
        }
        let (Some(vendor_id), Some(device_id)) = (hex("vendor"), hex("device")) else { continue };
        let vendor = vendor_from_id(vendor_id);
        let maker = match vendor {
            Vendor::Nvidia => "NVIDIA",
            Vendor::Amd => "AMD",
            Vendor::Intel => "Intel",
            Vendor::Other => "Graphics card",
        };
        let name = match pci_name(names, vendor_id, device_id) {
            Some(n) if n.to_lowercase().contains(&maker.to_lowercase()) => n,
            Some(n) => format!("{maker} {n}"),
            None => format!("{maker} graphics ({vendor_id:04x}:{device_id:04x})"),
        };
        let built_in = vendor == Vendor::Intel && address.ends_with(":00:02.0");
        let said = std::fs::read_to_string(dev.join("mem_info_vram_total")).ok().and_then(|t| t.trim().parse::<u64>().ok());
        let vram_gb = if built_in { 0.0 } else { round1(said.unwrap_or(0) as f64 / GB) };
        let integrated = built_in || (vendor == Vendor::Amd || vendor == Vendor::Other) && vram_gb < 2.0;
        gpus.push((address, Gpu { name, vendor, vram_gb, integrated }));
    }
    gpus
}

/// A device's name from the text of `pci.ids`: the part in square brackets when there is one
/// ("GA104 [GeForce RTX 3070]" reads "GeForce RTX 3070").
#[cfg(any(target_os = "linux", test))]
fn pci_name(ids: &str, vendor: u32, device: u32) -> Option<String> {
    let (v, d) = (format!("{vendor:04x}  "), format!("\t{device:04x}  "));
    let mut inside = false;
    for line in ids.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            inside = line.to_lowercase().starts_with(&v);
        } else if inside && line.to_lowercase().starts_with(&d) {
            let full = line[d.len()..].trim();
            let name = match (full.rfind('['), full.rfind(']')) {
                (Some(a), Some(b)) if a < b => &full[a + 1..b],
                _ => full,
            };
            return Some(name.trim().to_string()).filter(|n| !n.is_empty());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_graphics_cards_are_read_from_the_systems_own_lists() {
        let ids = "# comment\n8086  Intel Corporation\n\t7d55  Meteor Lake-P [Intel Arc Graphics]\n\t\t1028 0c6f  Some laptop\n10de  NVIDIA Corporation\n\t2484  GA104 [GeForce RTX 3070]\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73bf  Navi 21 [Radeon RX 6800/6800 XT / 6900 XT]\n";
        assert_eq!(pci_name(ids, 0x10de, 0x2484).as_deref(), Some("GeForce RTX 3070"));
        assert_eq!(pci_name(ids, 0x8086, 0x7d55).as_deref(), Some("Intel Arc Graphics"));
        assert!(pci_name(ids, 0x10de, 0x7d55).is_none() && pci_name(ids, 0x1234, 0x2484).is_none());
    }

    // (Windows has no ':' in folder names, which the addresses have.)
    #[cfg(unix)]
    #[test]
    fn linux_graphics_cards_are_found_among_the_devices() {
        let ids = "8086  Intel Corporation\n\t7d55  Meteor Lake-P [Intel Arc Graphics]\n10de  NVIDIA Corporation\n\t2484  GA104 [GeForce RTX 3070]\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73bf  Navi 21 [Radeon RX 6800/6800 XT / 6900 XT]\n";
        let devices = std::env::temp_dir().join(format!("locruss-pci-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&devices);
        let card = |address: &str, files: &[(&str, &str)]| {
            std::fs::create_dir_all(devices.join(address)).unwrap();
            for (f, text) in files {
                std::fs::write(devices.join(address).join(f), text).unwrap();
            }
        };
        let big = "0x0000000080000000 0x0000000080ffffff 0x0000000000140204\n0x0000004000000000 0x00000043ffffffff 0x000000000014220c\n0x0000000000000000 0x0000000000000000 0x0000000000000000\n";
        let small = "0x00000000a0000000 0x00000000afffffff 0x000000000014220c\n";
        card("0000:00:02.0", &[("vendor", "0x8086\n"), ("device", "0x7d55\n"), ("class", "0x030000\n"), ("resource", big)]); // built in, whatever its windows
        card("0000:01:00.0", &[("vendor", "0x10de\n"), ("device", "0x2484\n"), ("class", "0x030000\n"), ("resource", small)]);
        card("0000:03:00.0", &[("vendor", "0x1002\n"), ("device", "0x73bf\n"), ("class", "0x030000\n"), ("mem_info_vram_total", "17163091968\n"), ("resource", small)]);
        card("0000:04:00.0", &[("vendor", "0x8086\n"), ("device", "0x56a0\n"), ("class", "0x030000\n"), ("resource", big)]); // a card of Intel's with memory of its own
        card("0000:00:1f.3", &[("vendor", "0x8086\n"), ("device", "0x0001\n"), ("class", "0x040300\n")]); // sound, not a display
        card("0000:05:00.0", &[("vendor", "0x1002\n"), ("device", "0x0002\n")]); // no class: not taken for a card
        let gpus = gpus_in(&devices, ids);
        let seen: Vec<(&str, &str, bool, f64)> = gpus.iter().map(|(a, g)| (a.as_str(), g.name.as_str(), g.integrated, g.vram_gb)).collect();
        assert_eq!(
            seen,
            [
                ("0000:00:02.0", "Intel Arc Graphics", true, 0.0),
                ("0000:01:00.0", "NVIDIA GeForce RTX 3070", false, 0.0),
                ("0000:03:00.0", "AMD Radeon RX 6800/6800 XT / 6900 XT", false, 16.0),
                ("0000:04:00.0", "Intel graphics (8086:56a0)", false, 0.0),
            ]
        );
        assert!(gpus_in(&devices.join("missing"), ids).is_empty());
        let _ = std::fs::remove_dir_all(&devices);
    }
}
