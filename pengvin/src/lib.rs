//! OpenVault for PengVIn: the native Linux build of the plugin in the repository root.
//!
//! The door, gate and robbery site logic follows `../../src/lib.rs`. What differs is how the title's
//! memory and functions are reached (PengVIn's guarded host calls instead of Win32) and that the
//! main settings can also be changed live from PengVIn's Mods page.

#[path = "../../src/sigs.rs"]
mod sigs;

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use pengvin_mod::config::ConfigId;
use pengvin_mod::{Host, LogLevel, NativeMod, declare_mod};

const EXPECT_IMAGE_SIZE: u32 = 184_995_840;
const EXPECT_TIMESTAMP: u32 = 0x6AF7_83D4;

const RVA_GET_DOOR_COMP: usize = 0x04FB_BE70;
const RVA_SET_FLAG_LAYER: usize = 0x0136_0120;
const RVA_SET_OPEN_RATIO: usize = 0x005E_8200;
const RVA_SWING_AWAY: usize = 0x03AE_8940;
const RVA_GET_OPEN_RATIO: usize = 0x03AE_9520;
const RVA_GET_MODEL_INFO: usize = 0x04E9_29D0;
const RVA_G_OBJECT_POOL: usize = 0x0ABB_E2E8;
const RVA_G_LOCAL_PLAYER: usize = 0x0AB5_6E38;

const ENT_MODEL_PTR: usize = 0x20;
const ENT_ID: usize = 0x9C;
const ENT_POS: usize = 0x70;
const MODEL_ID: usize = 0x5C;
const MODEL_INFO_HASH: usize = 0x60;
const COMP_LOCK: usize = 0x40;
const COMP_TYPE: usize = 0x7E;
const COMP_TYPE_HINGED: u8 = 3;
const POOL_DATA: usize = 0x00;
const POOL_ELEM: usize = 0x08;
const POOL_COUNT: usize = 0x0C;
const POOL_FLAGS: usize = 0x28;
const POOL_MASK: usize = 0x30;

const RVA_GATE_LOADING: usize = 0x0745_3ED0;
const RVA_GATE_INIT_DONE: usize = 0x092E_0460;
const RVA_GATE_A: usize = 0x0744_6278;
const RVA_GATE_B: usize = 0x0ABB_E2E0;
const RVA_GATE_C: usize = 0x0ABB_E2E1;

const RVA_SITE_PTRS: usize = 0x0AB7_67F0;
const RVA_SITE_COUNT: usize = 0x0AB7_6970;
const MAX_SITES: usize = 48;
const SITE_FLAGS_HI: usize = 0x215;
const SITE_BIT_NO_ALARM: u8 = 0x04;
const SITE_BIT_NO_POLICE: u8 = 0x10;

const RVA_ALARM_START: usize = 0x02DD_BC90;
const ALARM_START_PROLOGUE: [u8; 14] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec,
];
/// The function returns nothing, so a `ret` as its first byte is enough to block it. One byte also
/// means no thread can ever run a half-written patch.
const ALARM_START_RET: [u8; 1] = [0xC3];

const DEFAULT_INI: &str = include_str!("../../vault-open.ini");

const KNOWN_VAULT_MODELS: &[u64] = &[0x88F8_E777_9331_7CE0, 0xEE93_20A6_59DC_5F42];

const LAYER_UNLOCK: [u32; 3] = [0, 0, 1];
const LAYER_OVERRIDE: [u32; 3] = [1, 0, 0];

#[derive(Clone, Copy)]
struct FnAddrs {
    get_door_comp: usize,
    set_flag_layer: usize,
    swing_away: usize,
    set_open_ratio: usize,
    get_open_ratio: usize,
    get_model_info: usize,
}

#[derive(Clone)]
struct Config {
    enabled: bool,
    models: Vec<u64>,
    radius: f32,
    interval: f64,
    open_threshold: f32,
    require_hinged: bool,
    max_doors: usize,
    probe: bool,
    start_delay: f64,
    full_open: f32,
    retry_secs: f64,
    force_flag: u32,
    block_alarm: bool,
    no_police_timer: bool,
    site_interval: f64,
    diag: bool,
    block_alarm_start: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            models: KNOWN_VAULT_MODELS.to_vec(),
            radius: 10.0,
            interval: 1.0,
            open_threshold: 0.7,
            require_hinged: true,
            max_doors: 8,
            probe: false,
            start_delay: 5.0,
            full_open: 0.97,
            retry_secs: 3.0,
            force_flag: 0,
            block_alarm: true,
            no_police_timer: false,
            site_interval: 0.25,
            diag: false,
            block_alarm_start: true,
        }
    }
}

enum Phase {
    Unverified,
    Ready(FnAddrs, usize),
    Failed,
}

struct State {
    cfg: Config,
    phase: Phase,
    acc: f64,
    clock: f64,
    once: HashMap<(usize, u8), f64>,
    probed: Vec<u64>,
    stats_logged: bool,
    cursor: usize,
    flags_buf: Vec<u8>,
    chunk_buf: Vec<u8>,
    slow_count: u32,
    attempts: HashMap<usize, u32>,
    gate_since: Option<Instant>,
    gate_announced: bool,
    last_gate_log: Instant,
    acc_sites: f64,
    site_marks: HashMap<usize, u8>,
    sites_logged: usize,
    snaps: HashMap<usize, Vec<u8>>,
    diag_lines: usize,
    alarm_start_patched: bool,
}

impl State {
    fn new(cfg: Config) -> Self {
        Self {
            cfg,
            phase: Phase::Unverified,
            acc: 0.0,
            clock: 0.0,
            once: HashMap::new(),
            probed: Vec::new(),
            stats_logged: false,
            cursor: 0,
            flags_buf: Vec::new(),
            chunk_buf: Vec::new(),
            slow_count: 0,
            attempts: HashMap::new(),
            gate_since: None,
            gate_announced: false,
            last_gate_log: Instant::now(),
            acc_sites: 0.0,
            site_marks: HashMap::new(),
            sites_logged: 0,
            snaps: HashMap::new(),
            diag_lines: 0,
            alarm_start_patched: false,
        }
    }

    fn first(&mut self, e: usize, kind: u8) -> bool {
        if self.once.len() > 512 {
            self.once.clear();
        }
        if self.once.contains_key(&(e, kind)) {
            return false;
        }
        self.once.insert((e, kind), self.clock);
        true
    }

    fn rate(&mut self, e: usize, kind: u8, secs: f64) -> bool {
        if self.once.len() > 512 {
            self.once.clear();
        }
        match self.once.get(&(e, kind)) {
            Some(t) if self.clock - *t < secs => false,
            _ => {
                self.once.insert((e, kind), self.clock);
                true
            }
        }
    }
}

fn decode_pos_bytes(a: &[u8]) -> Option<[f32; 3]> {
    if a.len() < 16 {
        return None;
    }
    let f = |o: usize| f32::from_le_bytes([a[o], a[o + 1], a[o + 2], a[o + 3]]);
    let lo = i16::from_le_bytes([a[12], a[13]]) as f32;
    let hi = i16::from_le_bytes([a[14], a[15]]) as f32;
    let p = [f(0) + lo * 32.0, f(4) + hi * 32.0, f(8)];
    if p.iter().all(|v| v.is_finite() && v.abs() < 1.0e6) {
        Some(p)
    } else {
        None
    }
}

fn parse_hash(s: &str) -> Option<u64> {
    let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    if t.is_empty() || t.len() > 16 {
        return None;
    }
    u64::from_str_radix(t, 16).ok()
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<String>()
}

fn load_ini_config(host: Host) -> Config {
    let mut candidates = Vec::new();
    let data_dir = host.data_dir();
    if !data_dir.is_empty() {
        candidates.push(PathBuf::from(data_dir).join("vault-open.ini"));
    }
    let mod_dir = host.mod_dir();
    if !mod_dir.is_empty() {
        candidates.push(PathBuf::from(mod_dir).join("vault-open.ini"));
    }

    let mut text = None;
    for c in &candidates {
        if let Ok(md) = std::fs::metadata(c)
            && md.len() <= 64 * 1024
            && let Ok(t) = std::fs::read_to_string(c)
        {
            host.log(LogLevel::Info, &format!("config: {}", c.display()));
            text = Some(t);
            break;
        }
    }
    let text = text.unwrap_or_else(|| {
        host.log(LogLevel::Info, "no vault-open.ini in the data or mod folder; using the built-in one");
        DEFAULT_INI.to_owned()
    });
    parse_ini(&text, |msg| host.log(LogLevel::Warn, msg))
}

fn parse_ini(text: &str, warn: impl Fn(&str)) -> Config {
    let mut cfg = Config::default();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') || line.starts_with('[')
        {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.split(';').next().unwrap_or("").trim();
        match k.as_str() {
            "enabled" => {
                if let Some(b) = parse_bool(v) {
                    cfg.enabled = b;
                }
            }
            "models" => {
                for tok in v.split(|c: char| c == ',' || c.is_whitespace()) {
                    if tok.is_empty() {
                        continue;
                    }
                    match parse_hash(tok) {
                        Some(h) if h != 0 => {
                            if !cfg.models.contains(&h) {
                                cfg.models.push(h);
                            }
                        }
                        _ => warn(&format!("ignoring bad model hash '{tok}'")),
                    }
                }
            }
            "radius" => {
                if let Ok(x) = v.parse::<f32>()
                    && x.is_finite()
                {
                    cfg.radius = x.clamp(0.5, 200.0);
                }
            }
            "full_open" => {
                if let Ok(x) = v.parse::<f32>()
                    && x.is_finite()
                {
                    cfg.full_open = x.clamp(0.5, 1.0);
                }
            }
            "retry_secs" => {
                if let Ok(x) = v.parse::<f64>()
                    && x.is_finite()
                {
                    cfg.retry_secs = x.clamp(0.5, 120.0);
                }
            }
            "force_flag" => {
                if let Some(b) = parse_bool(v) {
                    cfg.force_flag = u32::from(b);
                }
            }
            "start_delay_s" => {
                if let Ok(x) = v.parse::<f64>()
                    && x.is_finite()
                {
                    cfg.start_delay = x.clamp(0.0, 3600.0);
                }
            }
            "interval_ms" => {
                if let Ok(x) = v.parse::<f64>()
                    && x.is_finite()
                {
                    cfg.interval = x.clamp(50.0, 10_000.0) / 1000.0;
                }
            }
            "open_threshold" => {
                if let Ok(x) = v.parse::<f32>()
                    && x.is_finite()
                {
                    cfg.open_threshold = x.clamp(0.05, 0.95);
                }
            }
            "require_hinged" => {
                if let Some(b) = parse_bool(v) {
                    cfg.require_hinged = b;
                }
            }
            "max_doors" => {
                if let Ok(x) = v.parse::<usize>() {
                    cfg.max_doors = x.clamp(1, 32);
                }
            }
            "block_alarm" => {
                if let Some(b) = parse_bool(v) {
                    cfg.block_alarm = b;
                }
            }
            "no_police_timer" => {
                if let Some(b) = parse_bool(v) {
                    cfg.no_police_timer = b;
                }
            }
            "site_interval_ms" => {
                if let Ok(x) = v.parse::<f64>()
                    && x.is_finite()
                {
                    cfg.site_interval = x.clamp(50.0, 5000.0) / 1000.0;
                }
            }
            "block_alarm_start" => {
                if let Some(b) = parse_bool(v) {
                    cfg.block_alarm_start = b;
                }
            }
            "diag" => {
                if let Some(b) = parse_bool(v) {
                    cfg.diag = b;
                }
            }
            "probe" => {
                if let Some(b) = parse_bool(v) {
                    cfg.probe = b;
                }
            }
            _ => warn(&format!("unknown ini key '{k}'")),
        }
    }
    cfg
}

struct OpenVault {
    host: Host,
    dead: AtomicBool,
    state: Mutex<State>,
}

impl OpenVault {
    fn read_into(&self, addr: usize, buf: &mut [u8]) -> bool {
        if addr < 0x10000 || buf.is_empty() {
            return false;
        }
        self.host.memory().read(addr, buf)
    }

    fn readable(&self, addr: usize, len: usize) -> bool {
        if len == 0 {
            return true;
        }
        if addr < 0x10000 {
            return false;
        }
        self.host.memory().is_readable(addr, len)
    }

    fn rd<T: Copy>(&self, addr: usize) -> Option<T> {
        if addr < 0x10000 {
            return None;
        }
        // SAFETY: guarded memory read through host API.
        unsafe { self.host.memory().read_val::<T>(addr) }
    }

    fn decode_pos(&self, e: usize) -> Option<[f32; 3]> {
        let a: [u8; 16] = self.rd(e + ENT_POS)?;
        decode_pos_bytes(&a)
    }

    fn verify_and_bind(&self) -> Result<(FnAddrs, usize), String> {
        let base = self.host.title_base();
        if base < 0x10000 {
            return Err("title image base unavailable".to_owned());
        }
        let img_sz = self.host.title_image_size();
        let ts = self.host.title_timestamp();
        if img_sz != EXPECT_IMAGE_SIZE || ts != EXPECT_TIMESTAMP {
            return Err(format!(
                "title image at {base:#x} is not the expected build (got size {img_sz}, timestamp {ts:#x}; need {EXPECT_IMAGE_SIZE}, {EXPECT_TIMESTAMP:#x})"
            ));
        }
        for s in sigs::SIGS {
            let a = base + s.rva;
            let mut got = vec![0u8; s.bytes.len()];
            if !self.read_into(a, &mut got) {
                return Err(format!("{} at rva {:#x} is not readable", s.name, s.rva));
            }
            if got.as_slice() != s.bytes {
                return Err(format!(
                    "{} at rva {:#x} does not match expected bytes",
                    s.name, s.rva
                ));
            }
        }
        Ok((
            FnAddrs {
                get_door_comp: base + RVA_GET_DOOR_COMP,
                set_flag_layer: base + RVA_SET_FLAG_LAYER,
                swing_away: base + RVA_SWING_AWAY,
                set_open_ratio: base + RVA_SET_OPEN_RATIO,
                get_open_ratio: base + RVA_GET_OPEN_RATIO,
                get_model_info: base + RVA_GET_MODEL_INFO,
            },
            base,
        ))
    }

    fn call_get_door_comp(&self, f: &FnAddrs, id: u32) -> usize {
        // SAFETY: verified signature & Win64 integer ABI; guarded by host call_win64.
        unsafe { self.host.memory().call_win64(f.get_door_comp, &[u64::from(id)]) }
            .map_or(0, |r| r as usize)
    }

    fn call_get_model_info(&self, f: &FnAddrs, id: u32) -> usize {
        // SAFETY: verified signature & Win64 integer ABI; guarded by host call_win64.
        unsafe { self.host.memory().call_win64(f.get_model_info, &[u64::from(id)]) }
            .map_or(0, |r| r as usize)
    }

    fn call_set_flag_layer(&self, f: &FnAddrs, lock: usize, layer: u32, vals: &[u32; 3], force: u32) {
        // SAFETY: verified signature & Win64 integer/pointer ABI; `vals` lives for the call.
        let _ = unsafe {
            self.host.memory().call_win64(
                f.set_flag_layer,
                &[
                    lock as u64,
                    u64::from(layer),
                    vals.as_ptr() as u64,
                    u64::from(force),
                ],
            )
        };
    }

    fn call_swing_away(&self, f: &FnAddrs, comp: usize, ratio: f32, a: u32, b: u32) {
        let addr = f.swing_away;
        let _ = self.host.memory_ext().run_guarded(|| {
            // SAFETY: verified build 1.0.2.1 Win64 float-ABI function under hardware fault guard.
            let func: unsafe extern "win64" fn(usize, f32, u32, u32) =
                unsafe { std::mem::transmute(addr) };
            unsafe { func(comp, ratio, a, b) };
        });
    }

    fn call_set_open_ratio(&self, f: &FnAddrs, lock: usize, ratio: f32, force: u32, flags: u32) {
        let addr = f.set_open_ratio;
        let _ = self.host.memory_ext().run_guarded(|| {
            // SAFETY: verified build 1.0.2.1 Win64 float-ABI function under hardware fault guard.
            let func: unsafe extern "win64" fn(usize, f32, u32, u32) =
                unsafe { std::mem::transmute(addr) };
            unsafe { func(lock, ratio, force, flags) };
        });
    }

    fn call_get_open_ratio(&self, f: &FnAddrs, comp: usize) -> f32 {
        let addr = f.get_open_ratio;
        self.host
            .memory_ext()
            .run_guarded(|| {
                // SAFETY: verified build 1.0.2.1 Win64 float-ABI function under hardware fault guard.
                let func: unsafe extern "win64" fn(usize) -> f32 =
                    unsafe { std::mem::transmute(addr) };
                unsafe { func(comp) }
            })
            .unwrap_or(0.0)
    }

    fn model_hash(&self, f: &FnAddrs, e: usize) -> Option<(u64, u64)> {
        let m: usize = self.rd(e + ENT_MODEL_PTR)?;
        if m < 0x10000 {
            return None;
        }
        let id: u32 = self.rd(m + MODEL_ID)?;
        let direct: u64 = self.rd(m + MODEL_INFO_HASH).unwrap_or(0);
        let info = self.call_get_model_info(f, id);
        if info < 0x10000 {
            return None;
        }
        let h: u64 = self.rd(info + MODEL_INFO_HASH)?;
        Some((h, direct))
    }

    fn handle_door(&self, st: &mut State, f: &FnAddrs, e: usize, dist: f32, model: u64) {
        let Some(id) = self.rd::<u32>(e + ENT_ID) else {
            return;
        };
        let comp = self.call_get_door_comp(f, id);
        if comp < 0x10000 || !self.readable(comp, 0x100) {
            if st.first(e, 1) {
                self.host.log(
                    LogLevel::Warn,
                    &format!(
                        "entity {e:#x} model {model:#018x} has no door component (id {id:#x})"
                    ),
                );
            }
            return;
        }
        let Some(lock) = self.rd::<usize>(comp + COMP_LOCK) else {
            return;
        };
        if lock <= 0x10000 || !self.readable(lock, 0x110) {
            if st.first(e, 2) {
                self.host.log(
                    LogLevel::Warn,
                    &format!("door component {comp:#x} has no usable lock object ({lock:#x})"),
                );
            }
            return;
        }
        let Some(ty) = self.rd::<u8>(comp + COMP_TYPE) else {
            return;
        };
        if st.cfg.require_hinged && ty != COMP_TYPE_HINGED {
            if st.first(e, 3) {
                self.host.log(
                    LogLevel::Warn,
                    &format!(
                        "door entity {e:#x} model {model:#018x} has component type {ty} (not hinged); skipped"
                    ),
                );
            }
            return;
        }
        if st.first(e, 4) {
            self.host.log(
                LogLevel::Info,
                &format!(
                    "door found: entity {e:#x} model {model:#018x} comp {comp:#x} lock {lock:#x} type {ty} dist {dist:.2}"
                ),
            );
        }
        let ratio = self.call_get_open_ratio(f, comp);
        let mag = if ratio.is_finite() { ratio.abs() } else { 0.0 };
        if mag >= st.cfg.full_open {
            st.attempts.remove(&e);
            if st.rate(e, 6, 120.0) {
                self.host.log(
                    LogLevel::Info,
                    &format!("door entity {e:#x} is fully open (ratio {ratio:.3}); leaving alone"),
                );
            }
            return;
        }
        let tries = *st.attempts.get(&e).unwrap_or(&0);
        let wait = if tries >= 6 { 30.0 } else { st.cfg.retry_secs };
        if !st.rate(e, 7, wait) {
            return;
        }
        st.attempts.insert(e, tries + 1);
        for layer in 0..=10u32 {
            self.call_set_flag_layer(f, lock, layer, &LAYER_UNLOCK, 0);
        }
        self.call_set_flag_layer(f, lock, 11, &LAYER_OVERRIDE, 0);
        if mag < 0.05 {
            self.call_swing_away(f, comp, 1.0, 1, 7);
            self.call_set_open_ratio(f, lock, 1.0, st.cfg.force_flag, 7);
        } else {
            let target = if ratio < 0.0 { -1.0 } else { 1.0 };
            self.call_set_open_ratio(f, lock, target, st.cfg.force_flag, 7);
        }
        self.host.log(
            LogLevel::Info,
            &format!(
                "door entity {e:#x}: ratio {ratio:.3} -> opening (attempt {}, force_flag {})",
                tries + 1,
                st.cfg.force_flag
            ),
        );
    }

    fn gate_values(&self, base: usize) -> Option<(u32, u8, u8, u8, u8)> {
        let loading: u32 = self.rd(base + RVA_GATE_LOADING)?;
        let init: u8 = self.rd(base + RVA_GATE_INIT_DONE)?;
        let a: u8 = self.rd(base + RVA_GATE_A)?;
        let b: u8 = self.rd(base + RVA_GATE_B)?;
        let c: u8 = self.rd(base + RVA_GATE_C)?;
        Some((loading, init, a, b, c))
    }

    fn gate_open(&self, base: usize) -> bool {
        matches!(self.gate_values(base), Some((0, 1, 0, 0, 0)))
    }

    fn run_doors(&self, st: &mut State, f: &FnAddrs, base: usize) {
        let Some(ped) = self.rd::<usize>(base + RVA_G_LOCAL_PLAYER).filter(|&v| v > 0x10000) else {
            return;
        };
        let Some(pp) = self.decode_pos(ped) else {
            return;
        };
        let Some(pool) = self.rd::<usize>(base + RVA_G_OBJECT_POOL).filter(|&v| v > 0x10000) else {
            return;
        };
        let data: usize = self.rd(pool + POOL_DATA).unwrap_or(0);
        let elem: u32 = self.rd(pool + POOL_ELEM).unwrap_or(0);
        let count: u32 = self.rd(pool + POOL_COUNT).unwrap_or(0);
        let flags: usize = self.rd(pool + POOL_FLAGS).unwrap_or(0);
        let mask: u32 = self.rd(pool + POOL_MASK).unwrap_or(0);
        if data < 0x10000
            || flags < 0x10000
            || !(0xA0..=0x4000).contains(&elem)
            || !(0x40..=0x8000).contains(&count)
        {
            if !st.stats_logged {
                self.host.log(
                    LogLevel::Warn,
                    &format!(
                        "object pool looks invalid (data {data:#x} elem {elem:#x} count {count:#x} flags {flags:#x})"
                    ),
                );
                st.stats_logged = true;
            }
            return;
        }
        let (elem, count) = (elem as usize, count as usize);
        if st.cursor == 0 || st.flags_buf.len() != count * 4 {
            st.cursor = 0;
            st.flags_buf.resize(count * 4, 0);
            if !self.read_into(flags, &mut st.flags_buf[..]) {
                return;
            }
        }
        if !st.stats_logged {
            self.host.log(
                LogLevel::Info,
                &format!(
                    "object pool: data {data:#x} elem {elem:#x} count {count} flags {flags:#x} mask {mask:#x}"
                ),
            );
            st.stats_logged = true;
        }
        const CHUNK: usize = 256;
        let r2 = st.cfg.radius * st.cfg.radius;
        let mut handled = 0usize;
        let started = Instant::now();
        let mut buf = std::mem::take(&mut st.chunk_buf);
        buf.resize(CHUNK * elem, 0);
        let mut i0 = if st.cursor < count { st.cursor } else { 0 };
        st.cursor = 0;
        'sweep: while i0 < count {
            if started.elapsed().as_micros() > 3000 {
                st.cursor = i0;
                break;
            }
            let n = CHUNK.min(count - i0);
            let live = |st: &State, i: usize| -> bool {
                let o = i * 4;
                let fl = u32::from_le_bytes([
                    st.flags_buf[o],
                    st.flags_buf[o + 1],
                    st.flags_buf[o + 2],
                    st.flags_buf[o + 3],
                ]);
                (!fl & mask) == 0
            };
            let any = (i0..i0 + n).any(|i| live(st, i));
            if any && self.read_into(data + i0 * elem, &mut buf[..n * elem]) {
                for j in 0..n {
                    let i = i0 + j;
                    if !live(st, i) {
                        continue;
                    }
                    let eb = &buf[j * elem..(j + 1) * elem];
                    let vt = u64::from_le_bytes([
                        eb[0], eb[1], eb[2], eb[3], eb[4], eb[5], eb[6], eb[7],
                    ]);
                    if vt <= 0x10000 {
                        continue;
                    }
                    let Some(p) = decode_pos_bytes(&eb[ENT_POS..ENT_POS + 16]) else {
                        continue;
                    };
                    let d2 = (p[0] - pp[0]).powi(2)
                        + (p[1] - pp[1]).powi(2)
                        + (p[2] - pp[2]).powi(2);
                    if !(d2 <= r2) {
                        continue;
                    }
                    let e = data + i * elem;
                    let Some((model, direct)) = self.model_hash(f, e) else {
                        continue;
                    };
                    if st.cfg.probe && !st.probed.contains(&model) && st.probed.len() < 256 {
                        st.probed.push(model);
                        let id: u32 = self.rd(e + ENT_ID).unwrap_or(0);
                        let comp = self.call_get_door_comp(f, id);
                        let ty = if comp > 0x10000 {
                            self.rd::<u8>(comp + COMP_TYPE).map_or(-1, i32::from)
                        } else {
                            -1
                        };
                        self.host.log(
                            LogLevel::Info,
                            &format!(
                                "probe: model {model:#018x} (direct {direct:#018x}) entity {e:#x} dist {:.2} door_comp {comp:#x} type {ty}",
                                d2.sqrt()
                            ),
                        );
                    }
                    if !st.cfg.models.contains(&model) {
                        continue;
                    }
                    self.handle_door(st, f, e, d2.sqrt(), model);
                    handled += 1;
                    if handled >= st.cfg.max_doors {
                        break 'sweep;
                    }
                }
            }
            i0 += n;
        }
        st.chunk_buf = buf;
    }

    fn site_list(&self, base: usize) -> Vec<usize> {
        let Some(n) = self.rd::<u32>(base + RVA_SITE_COUNT) else {
            return Vec::new();
        };
        let n = (n as usize).min(MAX_SITES);
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let Some(p) = self.rd::<usize>(base + RVA_SITE_PTRS + i * 8) else {
                break;
            };
            if p > 0x10000 && self.readable(p, SITE_FLAGS_HI + 1) {
                out.push(p);
            }
        }
        out
    }

    fn diag_sites(&self, st: &mut State, base: usize) {
        for (idx, site) in self.site_list(base).into_iter().enumerate() {
            let mut snap = Vec::with_capacity(69);
            let mut b4 = [0u8; 4];
            let mut b1 = [0u8; 1];
            let mut b8 = [0u8; 8];
            self.read_into(site + 0x214, &mut b4);
            snap.extend_from_slice(&b4);
            self.read_into(site + 0x48d, &mut b1);
            snap.extend_from_slice(&b1);
            self.read_into(site + 0x484, &mut b8);
            snap.extend_from_slice(&b8);
            let mut b8b = [0u8; 8];
            self.read_into(site + 0x438, &mut b8b);
            snap.extend_from_slice(&b8b);
            let mut b8c = [0u8; 8];
            self.read_into(site + 0x168, &mut b8c);
            let tm = usize::from_le_bytes(b8c);
            let mut tb = [0u8; 0x30];
            if tm > 0x10000 {
                self.read_into(tm, &mut tb);
            }
            snap.extend_from_slice(&tb);
            if st.snaps.get(&site) == Some(&snap) {
                continue;
            }
            if st.diag_lines >= 400 {
                return;
            }
            st.diag_lines += 1;
            let first = !st.snaps.contains_key(&site);
            st.snaps.insert(site, snap.clone());
            self.host.log(
                LogLevel::Info,
                &format!(
                    "diag t={:.2} site#{idx} {site:#x}{} flags214={} fired48d={} pend484={} incident438={} timer168={}",
                    st.clock,
                    if first { " (first)" } else { "" },
                    hex(&snap[0..4]),
                    hex(&snap[4..5]),
                    hex(&snap[5..13]),
                    hex(&snap[13..21]),
                    hex(&snap[21..])
                ),
            );
        }
        if st.snaps.len() > 256 {
            st.snaps.clear();
        }
    }

    fn run_sites(&self, st: &mut State, base: usize) {
        if st.cfg.diag {
            self.diag_sites(st, base);
        }
        let mut want = 0u8;
        if st.cfg.block_alarm {
            want |= SITE_BIT_NO_ALARM;
        }
        if st.cfg.no_police_timer {
            want |= SITE_BIT_NO_POLICE;
        }
        self.release_sites(st, base, !want);
        if want == 0 {
            return;
        }
        if st.site_marks.len() > 256 {
            st.site_marks.clear();
        }
        for site in self.site_list(base) {
            let Some(cur) = self.rd::<u8>(site + SITE_FLAGS_HI) else {
                continue;
            };
            let missing = want & !cur;
            if missing == 0 {
                continue;
            }
            let next = cur | missing;
            // SAFETY: guarded write of site suppression flags byte.
            if unsafe { self.host.memory().write(site + SITE_FLAGS_HI, &[next]) } {
                *st.site_marks.entry(site).or_insert(0) |= missing;
                if st.sites_logged < 64 {
                    st.sites_logged += 1;
                    self.host.log(
                        LogLevel::Info,
                        &format!(
                            "robbery site {site:#x}: flags {cur:#04x} -> {next:#04x} (alarm blocked: {}, police timer blocked: {})",
                            want & SITE_BIT_NO_ALARM != 0,
                            want & SITE_BIT_NO_POLICE != 0
                        ),
                    );
                }
            }
        }
    }

    /// Clears those of `bits` that this mod set, leaving bits the title set itself.
    fn release_sites(&self, st: &mut State, base: usize, bits: u8) {
        if st.site_marks.values().all(|marks| marks & bits == 0) {
            return;
        }
        let live = self.site_list(base);
        st.site_marks.retain(|&site, marks| {
            let clear = *marks & bits;
            if !live.contains(&site) {
                return false;
            }
            if clear != 0
                && let Some(cur) = self.rd::<u8>(site + SITE_FLAGS_HI)
            {
                // SAFETY: guarded write to a live site's flags byte.
                let _ = unsafe { self.host.memory().write(site + SITE_FLAGS_HI, &[cur & !clear]) };
            }
            *marks &= !clear;
            *marks != 0
        });
    }

    fn patch_alarm_start(&self, st: &mut State, base: usize) {
        if st.alarm_start_patched || !st.cfg.block_alarm_start {
            return;
        }
        let addr = base + RVA_ALARM_START;
        let mut cur = [0u8; ALARM_START_PROLOGUE.len()];
        if !self.read_into(addr, &mut cur) || cur != ALARM_START_PROLOGUE {
            self.host.log(
                LogLevel::Error,
                "alarm start function does not match the expected bytes; not patching",
            );
            st.cfg.block_alarm_start = false;
            return;
        }
        // SAFETY: the function's start was just verified; a single `ret` byte replaces its first.
        if unsafe {
            self.host.memory_ext().patch_live(addr, Some(&ALARM_START_PROLOGUE[..1]), &ALARM_START_RET)
        } {
            st.alarm_start_patched = true;
            self.host
                .log(LogLevel::Info, &format!("alarm start function at {addr:#x} is now blocked"));
        } else {
            self.host
                .log(LogLevel::Error, "could not patch the alarm start function; leaving it alone");
            st.cfg.block_alarm_start = false;
        }
    }

    fn unpatch_alarm_start(&self, st: &mut State, base: usize) {
        if !st.alarm_start_patched {
            return;
        }
        let addr = base + RVA_ALARM_START;
        // SAFETY: puts back the byte `patch_alarm_start` replaced, if it is still the one there.
        if unsafe {
            self.host.memory_ext().patch_live(addr, Some(&ALARM_START_RET), &ALARM_START_PROLOGUE[..1])
        } {
            self.host
                .log(LogLevel::Info, &format!("alarm start function at {addr:#x} restored"));
        } else {
            self.host.log(
                LogLevel::Warn,
                &format!("alarm start function at {addr:#x} could not be restored"),
            );
        }
        st.alarm_start_patched = false;
    }

    /// Undoes everything the mod changed in the title.
    fn undo_changes(&self, st: &mut State) {
        if let Phase::Ready(_, base) = st.phase {
            self.release_sites(st, base, !0);
            self.unpatch_alarm_start(st, base);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl NativeMod for OpenVault {
    fn init(host: Host) -> Result<Self, String> {
        let cfg = load_ini_config(host);
        host.log(
            LogLevel::Info,
            &format!(
                "open-vault initialized (radius {:.1}, interval {:.0} ms, models {})",
                cfg.radius,
                cfg.interval * 1000.0,
                cfg.models
                    .iter()
                    .map(|m| format!("{m:#018x}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        );
        Ok(Self {
            host,
            dead: AtomicBool::new(false),
            state: Mutex::new(State::new(cfg)),
        })
    }

    fn register(&self, host: Host) -> Result<(), String> {
        let user = std::ptr::from_ref(self) as usize;
        let cfg_api = host.config();

        // The ini's values are the defaults; what the player sets in PengVIn wins over them.
        let defaults = self.state().cfg.clone();

        let enabled_id = cfg_api
            .register_bool(
                "enabled",
                "Enable vault unlocker",
                "Unlocks and swings open nearby bank vault doors.",
                defaults.enabled,
                Some(on_enabled_change),
                user,
            )
            .ok_or_else(|| "failed to register 'enabled' setting".to_owned())?;
        let radius_id = cfg_api
            .register_float(
                "radius",
                "Scan radius (m)",
                "Distance around the player to search for vault doors.",
                f64::from(defaults.radius),
                0.5,
                200.0,
                0.5,
                Some(on_radius_change),
                user,
            )
            .ok_or_else(|| "failed to register 'radius' setting".to_owned())?;
        let hinged_id = cfg_api
            .register_bool(
                "require_hinged",
                "Require hinged doors",
                "Only unlock doors whose component type is hinged.",
                defaults.require_hinged,
                Some(on_hinged_change),
                user,
            )
            .ok_or_else(|| "failed to register 'require_hinged' setting".to_owned())?;
        let alarm_id = cfg_api
            .register_bool(
                "block_alarm",
                "Block robbery site alarms",
                "Sets the no-alarm flag on active robbery sites.",
                defaults.block_alarm,
                Some(on_block_alarm_change),
                user,
            )
            .ok_or_else(|| "failed to register 'block_alarm' setting".to_owned())?;
        let alarm_start_id = cfg_api
            .register_bool(
                "block_alarm_start",
                "Block alarm trigger function",
                "Patches the title alarm start routine so alarms cannot fire.",
                defaults.block_alarm_start,
                Some(on_block_alarm_start_change),
                user,
            )
            .ok_or_else(|| "failed to register 'block_alarm_start' setting".to_owned())?;
        let police_id = cfg_api
            .register_bool(
                "no_police_timer",
                "Block police timer",
                "Suppresses the robbery site police response timer.",
                defaults.no_police_timer,
                Some(on_no_police_change),
                user,
            )
            .ok_or_else(|| "failed to register 'no_police_timer' setting".to_owned())?;
        let probe_id = cfg_api
            .register_bool(
                "probe",
                "Log nearby door models",
                "Logs nearby entity model hashes for discovering additional vault doors.",
                defaults.probe,
                Some(on_probe_change),
                user,
            )
            .ok_or_else(|| "failed to register 'probe' setting".to_owned())?;

        let mut st = self.state();
        st.cfg.enabled = cfg_api.get_bool(enabled_id);
        st.cfg.radius = (cfg_api.get_float(radius_id) as f32).clamp(0.5, 200.0);
        st.cfg.require_hinged = cfg_api.get_bool(hinged_id);
        st.cfg.block_alarm = cfg_api.get_bool(alarm_id);
        st.cfg.block_alarm_start = cfg_api.get_bool(alarm_start_id);
        st.cfg.no_police_timer = cfg_api.get_bool(police_id);
        st.cfg.probe = cfg_api.get_bool(probe_id);
        Ok(())
    }

    fn tick(&self, _frame: u32, dt: f64, _player_ready: bool) {
        if self.dead.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut st) = self.state.try_lock() else {
            return;
        };
        if !st.cfg.enabled {
            self.undo_changes(&mut st);
            return;
        }
        let dt = if dt.is_finite() && dt > 0.0 {
            dt.min(1.0)
        } else {
            0.0
        };
        st.clock += dt;
        st.acc += dt;
        st.acc_sites += dt;
        let doors_due = st.acc >= st.cfg.interval;
        let sites_due = st.acc_sites >= st.cfg.site_interval;
        if !doors_due && !sites_due {
            return;
        }
        if doors_due {
            st.acc = 0.0;
        }
        if sites_due {
            st.acc_sites = 0.0;
        }
        if dt > 0.25 {
            return;
        }

        if matches!(st.phase, Phase::Unverified) {
            match self.verify_and_bind() {
                Ok((fns, base)) => {
                    self.host.log(
                        LogLevel::Info,
                        &format!("verified title build; image base {base:#x}; ready"),
                    );
                    st.phase = Phase::Ready(fns, base);
                }
                Err(e) => {
                    self.host
                        .log(LogLevel::Error, &format!("{e}; open-vault stays inactive"));
                    st.phase = Phase::Failed;
                    return;
                }
            }
        }
        let (fns, base) = match &st.phase {
            Phase::Ready(f, b) => (*f, *b),
            _ => return,
        };

        if !self.gate_open(base) {
            st.gate_since = None;
            if st.last_gate_log.elapsed().as_secs() >= 30 {
                st.last_gate_log = Instant::now();
                self.host.log(
                    LogLevel::Info,
                    &format!(
                        "waiting for world load (gate values {:?})",
                        self.gate_values(base)
                    ),
                );
            }
            return;
        }
        let since = *st.gate_since.get_or_insert_with(Instant::now);
        if since.elapsed().as_secs_f64() < st.cfg.start_delay {
            return;
        }
        if !st.gate_announced {
            st.gate_announced = true;
            self.host.log(
                LogLevel::Info,
                &format!(
                    "world ready (gate values {:?}); win32 tid {}",
                    self.gate_values(base),
                    self.host.memory().win32_tid()
                ),
            );
        }

        if sites_due {
            if st.cfg.block_alarm_start {
                self.patch_alarm_start(&mut st, base);
            } else {
                self.unpatch_alarm_start(&mut st, base);
            }
            self.run_sites(&mut st, base);
        }
        if !doors_due {
            return;
        }
        let t0 = Instant::now();
        self.run_doors(&mut st, &fns, base);
        let elapsed_ms = t0.elapsed().as_millis();
        if elapsed_ms > 15 {
            st.slow_count += 1;
            self.host.log(
                LogLevel::Warn,
                &format!("scan took {elapsed_ms} ms ({} slow so far)", st.slow_count),
            );
            if st.slow_count >= 3 {
                self.dead.store(true, Ordering::Relaxed);
                self.undo_changes(&mut st);
                self.host.log(
                    LogLevel::Error,
                    "scan is too slow; open-vault disabled for this session",
                );
            }
        }
    }

    fn shutdown(&self) {
        self.dead.store(true, Ordering::Relaxed);
        self.undo_changes(&mut self.state());
        self.host.log(LogLevel::Info, "open-vault shutting down");
    }
}

fn change(user: usize, f: impl FnOnce(&mut Config)) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `user` is the address `register` passed, valid until the mod's shutdown returns.
        if let Some(m) = unsafe { (user as *const OpenVault).as_ref() } {
            f(&mut m.state().cfg);
        }
    }));
}

unsafe extern "C" fn on_radius_change(user: usize, _id: ConfigId, value: f64) {
    change(user, |cfg| cfg.radius = (value as f32).clamp(0.5, 200.0));
}

macro_rules! on_bool_change {
    ($($name:ident => $field:ident),* $(,)?) => {$(
        unsafe extern "C" fn $name(user: usize, _id: ConfigId, value: bool) {
            change(user, |cfg| cfg.$field = value);
        }
    )*};
}

on_bool_change! {
    on_enabled_change => enabled,
    on_hinged_change => require_hinged,
    on_block_alarm_change => block_alarm,
    on_block_alarm_start_change => block_alarm_start,
    on_no_police_change => no_police_timer,
    on_probe_change => probe,
}

declare_mod!(OpenVault);

#[cfg(test)]
mod tests;
