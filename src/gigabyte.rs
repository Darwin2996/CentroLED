//! Placas base Gigabyte con controlador RGB Fusion 2 USB (ITE 8297/5702/5711/8950): luces de la
//! placa y de lo conectado a sus cabezales RGB y ARGB (ventiladores, tiras…).
//! Protocolo según el controlador "Gigabyte RGB Fusion 2 USB" de OpenRGB: informes de
//! característica de 64 bytes con ID 0xCC. No se guarda nada en la memoria de la placa.

use crate::devices::{Device, Driver, LedCaps, LedSetting, MODE_OFF};
use crate::hid::{HidDev, HidInfo};
use std::collections::HashSet;
use std::time::Duration;

const REPORT: u8 = 0xCC;
const PAGE: u16 = 0xFF89;
const USAGE: u16 = 0xCC;
const PIDS: [u16; 4] = [0x8297, 0x5702, 0x5711, 0x8950];

const STATIC: u8 = 1;
const PULSE: u8 = 2;
const FLASH: u8 = 3;
const CYCLE: u8 = 4;
const WAVE: u8 = 6;

pub const MODES: &[(&str, u8)] = &[
    ("Estático", STATIC),
    ("Respiración", PULSE),
    ("Parpadeo", FLASH),
    ("Ciclo de colores", CYCLE),
    ("Ola", WAVE),
    ("Apagado", MODE_OFF),
];

fn cmd(a: u8, b: u8, c: u8) -> [u8; 64] {
    let mut p = [0u8; 64];
    p[0] = REPORT;
    p[1] = a;
    p[2] = b;
    p[3] = c;
    p
}

/// Información del controlador (comando 0x60): nombre y opciones que admite.
fn info(dev: &HidDev) -> Option<[u8; 64]> {
    if !dev.set_feature(&cmd(0x60, 0, 0)) {
        return None;
    }
    let mut buf = [0u8; 64];
    buf[0] = REPORT;
    dev.get_feature(&mut buf).then_some(buf)
}

/// Paquete de efecto para la zona `led` (0..7 cabezales y luces de la placa, 8..10 sólo IT5711).
pub fn effect_packet(led: u8, s: &LedSetting) -> [u8; 64] {
    let mut p = [0u8; 64];
    p[0] = REPORT;
    p[1] = if led < 8 { 0x20 + led } else { 0x90 + (led - 8) };
    p[2..6].copy_from_slice(&(1u32 << led).to_le_bytes());
    let off = s.mode == MODE_OFF;
    let mode = if off { STATIC } else { s.mode };
    p[11] = mode;
    p[12] = if off { 0 } else { (s.bright as u32 * 255 / 100) as u8 };
    let (r, g, b) = if off { (0, 0, 0) } else { s.rgb };
    p[14..18].copy_from_slice(&[b, g, r, 0]);
    // Velocidad de Gigabyte: 0 (rápido) .. 9 (lento)
    let sp = 9 - (s.speed.min(100) as u32 * 9 / 100);
    let (mut per, mut p0, mut p1) = ([0u16; 4], 0u8, 0u8);
    match mode {
        PULSE => {
            per[0] = if sp <= 6 { 400 + sp * 100 } else { 1000 + (sp - 6) * 200 } as u16;
            per[1] = per[0];
            per[2] = 200;
        }
        FLASH => {
            per = [100, 100, (sp * 200 + 700) as u16, 0];
        }
        CYCLE => {
            per[0] = (sp * 100 + 300 + if sp > 8 { 1300 * (sp - 8) } else { 0 }) as u16;
            per[1] = per[0] - 200;
            p0 = 7;
        }
        WAVE => {
            per[0] = (((sp + 1) * (sp + 1) + (sp + 1) + 10) * 5 / 2) as u16;
            p0 = 7;
            p1 = 1;
        }
        _ => {}
    }
    if s.multi && matches!(mode, PULSE | FLASH) {
        p0 = 7;
    }
    for (i, v) in per.iter().enumerate() {
        p[22 + i * 2..24 + i * 2].copy_from_slice(&v.to_le_bytes());
    }
    p[30] = p0;
    p[31] = p1;
    p
}

pub fn apply(path: &[u16], pid: u16, s: &LedSetting) -> Result<(), String> {
    let dev = HidDev::open_feature(path).ok_or("No se pudo abrir el controlador RGB de la placa")?;
    let inf = info(&dev).ok_or("El controlador RGB de la placa no responde")?;
    let send = |p: &[u8; 64]| {
        let ok = dev.set_feature(p);
        std::thread::sleep(Duration::from_millis(5));
        ok
    };
    // Quitar el modo Dynamic Lighting de Windows (si lo admite) y el modo música.
    if inf[11] & 0x02 != 0 {
        send(&cmd(0x48, 0, 0));
    }
    send(&cmd(0x31, 0, 0));
    // Cabezales ARGB siguiendo los efectos de la placa (no color por LED).
    send(&cmd(0x32, 0, 0));
    let zones: u8 = if pid == 0x5711 { 11 } else { 8 };
    for led in 0..zones {
        if !send(&effect_packet(led, s)) {
            return Err("La placa no aceptó el efecto".into());
        }
    }
    let mask: u32 = (1u32 << zones) - 1;
    let mut a = cmd(0x28, 0, 0);
    a[2..6].copy_from_slice(&mask.to_le_bytes());
    if send(&a) { Ok(()) } else { Err("La placa no aplicó el efecto".into()) }
}

pub fn scan(all: &[HidInfo], handled: &mut HashSet<(u16, u16)>) -> Vec<Device> {
    let mut out = Vec::new();
    for i in all.iter().filter(|i| i.vid == 0x048D && PIDS.contains(&i.pid) && i.usage_page == PAGE && i.usage == USAGE) {
        if handled.contains(&(i.vid, i.pid)) {
            continue;
        }
        // Sólo si contesta como un RGB Fusion 2 (evita otros chips ITE con el mismo ID).
        let Some(inf) = HidDev::open_feature(&i.path).and_then(|d| info(&d)) else { continue };
        if inf[0] != REPORT {
            continue;
        }
        handled.insert((i.vid, i.pid));
        out.push(Device {
            key: format!("gigabyte-{:04x}", i.pid),
            name: "Placa base Gigabyte (RGB Fusion)".into(),
            kind: "Placa base",
            conn: "USB",
            battery: None,
            battery_note: "—",
            led: Some(LedCaps { modes: MODES.to_vec(), speed: true, multicolor: true, volatile: true, zones: vec![], pad_extras: false, keymap: false }),
            driver: Driver::Fusion2 { path: i.path.clone(), pid: i.pid },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_packet_matches_openrgb_layout() {
        let s = LedSetting { mode: PULSE, rgb: (0x11, 0x22, 0x33), bright: 100, speed: 100, multi: false };
        let p = effect_packet(5, &s);
        assert_eq!(&p[..6], &[0xCC, 0x25, 0x20, 0, 0, 0]);
        assert_eq!(p[11], PULSE);
        assert_eq!(p[12], 255);
        assert_eq!(&p[14..18], &[0x33, 0x22, 0x11, 0]);
        assert_eq!(u16::from_le_bytes([p[22], p[23]]), 400);
        assert_eq!(u16::from_le_bytes([p[26], p[27]]), 200);
        let off = effect_packet(0, &LedSetting { mode: MODE_OFF, ..s });
        assert_eq!((off[11], off[12], &off[14..17]), (STATIC, 0, &[0u8, 0, 0][..]));
    }
}
