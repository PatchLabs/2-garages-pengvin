//! 2-garages-pengvin — garage-capacity diagnostic probe (runtime route).
//!
//! The file-edit route is closed (the title never opens the catalog /
//! realestate `.zmt` files by path), so a doubled garage has to be a runtime
//! hook. Before hooking anything, this probe establishes ground truth from the
//! title's *own* item-database natives:
//!
//!  1. For each garage archetype (garage_01 / garage_02 / garage_03) the
//!     category the item database assigns it (`ITEMDATABASE_FILLOUT_ITEM_INFO`)
//!     and the vehicle-slot counts that category reports
//!     (`_ITEMDATABASE_GET_FITS_SLOT_COUNT` / `_HAS_SLOT_COUNT`) plus the slot
//!     ids it lists (`_ITEMDATABASE_GET_FITS_SLOT_INFO`). Capacity is
//!     category-driven, so this is the enforcement point a hook would target.
//!  2. The player's inventory handle and how many of each garage archetype they
//!     own (`_INVENTORY_GET_INVENTORY_ITEM_COUNT_WITH_ITEMID`).
//!  3. The live garage tree (properties collection → property → garage holder →
//!     garage → cars), with the raw instance record of one garage_01 and the
//!     garage_02, so what structurally lets a garage hold two cars shows up.
//!
//! Observation-only: every call is a read native and runs under the host's
//! fault guard, so the probe cannot perturb the inventory or crash the title.
//! The tree pass is guarded separately from the capacity pass, so a fault in
//! one cannot discard the other's output.
//!
//! Output: `garage-probe.log` in the mod dir (falling back to the data dir or
//! `/tmp`), plus a PengVIn log line on first success and whenever the picture
//! changes. Re-probes every few seconds and only logs when something differs,
//! so loading a different save or garage shows up live.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use pengvin_mod::ext::NativesExt;
use pengvin_mod::hooks::{Memory, Natives};
use pengvin_mod::{Host, LogLevel, NativeMod, declare_mod};

/// The title's name hash (Jenkins one-at-a-time, lower case), as Pandamart's.
const fn joaat(name: &[u8]) -> u32 {
    let mut h = 0u32;
    let mut i = 0;
    while i < name.len() {
        h = h.wrapping_add(name[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// `(native name, fallback hash)` pairs, from Pandamart's modsig table for
/// build 1.0.2.1. Resolved by name at init; the fallback covers a host whose
/// resolver does not know an internal (underscore-prefixed) native.
const NATIVES: [(&str, u64); 10] = [
    ("PLAYER_PED_ID", 0x6471_f11f_f69d_8a77),
    ("_INVENTORY_GET_INVENTORY_ID_FROM_PED", 0x5c09_919c_ec2d_cb5d),
    ("_INVENTORY_GET_INVENTORY_ITEM_COUNT_WITH_ITEMID", 0x0368_8421_1878_0fa2),
    ("ITEMDATABASE_FILLOUT_ITEM_INFO", 0x4023_ec4d_016f_5443),
    ("_ITEMDATABASE_GET_FITS_SLOT_COUNT", 0x4030_64b9_d68f_2e29),
    ("_ITEMDATABASE_GET_FITS_SLOT_INFO", 0x9312_ad9e_88de_f3eb),
    ("_ITEMDATABASE_GET_HAS_SLOT_COUNT", 0xa862_88ef_bbae_af97),
    ("INVENTORY_GET_GUID_FROM_ITEMID", 0xe7a3_7576_7792_02c1),
    ("INVENTORY_GET_INVENTORY_ITEM", 0x3b54_6f76_68ff_1710),
    ("_INVENTORY_GET_INVENTORY_ITEM_CHILD", 0xd4c7_c4bb_3265_b7a0),
];
const PLAYER_PED: usize = 0;
const INV_FROM_PED: usize = 1;
const ITEM_COUNT: usize = 2;
const ITEM_INFO: usize = 3;
const FITS_COUNT: usize = 4;
const FITS_INFO: usize = 5;
const HAS_COUNT: usize = 6;
const GUID_FROM_ITEMID: usize = 7;
const GET_ITEM: usize = 8;
const ITEM_CHILD: usize = 9;

/// garage_01 / garage_02 / garage_03 and the vehicle spots each is said to have.
const GARAGE_01: u32 = 0xb614_395b;
const GARAGE_02: u32 = 0x87d5_5cde;
const GARAGE_03: u32 = 0xfb90_4456;
const GARAGES: [(u32, &str, usize); 3] = [
    (GARAGE_01, "garage_01", 1),
    (GARAGE_02, "garage_02", 2),
    (GARAGE_03, "garage_03", 3),
];
const SLOT_V0: u32 = 0x2255_fa35;
const SLOT_V1: u32 = 0x1142_580e;
const SLOT_V2: u32 = joaat(b"slotid_vehicle_2");
const SLOT_GARAGE_CONTAINER: u32 = joaat(b"slotid_garage_container");

/// The properties collection's search addresses (Pandamart `places()`): the
/// inventory top, then the properties collection below it.
const TOP_ITEM_ID: u32 = 0x48c5_8e62;
const TOP_ITEM_SLOT: u32 = 0xa121_2100;
const PROPERTIES_ITEM_ID: u32 = 0xbad2_e902;
const PROPERTIES_ITEM_SLOT: u32 = 0x7802_a00f;
/// The city-save fallback GUID for the properties collection.
const PROPERTIES_CITY: [u32; 4] = [0x8000_0000, 0, 0x40d8_afd4, 0xcf45_7eaa];

/// The item-database global (a pointer), as an image-relative RVA.
const ITEM_DB_BASE: usize = 0xabb_9aa8;

/// Re-probe interval; the picture changes slowly, and the database loads late.
const PROBE_MS: u64 = 3000;

/// The bounded heap scan already located the `{guid, archetype}` item index; for
/// the write-verification cycle it is skipped to keep the run fast. Set `true`
/// to re-run the full memory reconnaissance.
const RUN_MEM_SCAN: bool = false;

fn slot_name(id: u32) -> &'static str {
    match id {
        SLOT_V0 => "slotid_vehicle_0",
        SLOT_V1 => "slotid_vehicle_1",
        SLOT_V2 => "slotid_vehicle_2",
        _ => "?",
    }
}

/// Lock a static/struct mutex, recovering from poisoning instead of panicking.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// An item as the read natives return it (Pandamart's `item_of` layout):
/// guid = out[0..4], id = out[4], parent = out[5..9], slot = out[9],
/// count = out[12] | out[13] << 32. `parent`/`count` are kept for fidelity to
/// the native's record (and possible follow-up checks) even where unread.
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Item {
    guid: [u32; 4],
    id: u32,
    parent: [u32; 4],
    slot: u32,
    count: i64,
}

fn item_of(out: &[u32; 64]) -> Item {
    Item {
        guid: [out[0], out[1], out[2], out[3]],
        id: out[4],
        parent: [out[5], out[6], out[7], out[8]],
        slot: out[9],
        count: i64::from(out[12]) | i64::from(out[13]) << 32,
    }
}

fn guid_str(g: &[u32; 4]) -> String {
    format!("{:08x}-{:08x}-{:08x}-{:08x}", g[0], g[1], g[2], g[3])
}

fn slot_label(slot: u32) -> &'static str {
    match slot {
        SLOT_V0 => "vehicle_0",
        SLOT_V1 => "vehicle_1",
        SLOT_V2 => "vehicle_2",
        SLOT_GARAGE_CONTAINER => "garage_container",
        _ => "?",
    }
}

/// The item with `guid`, if the inventory holds it, plus the raw words the
/// native wrote (the instance-level record). The title marks "found" with
/// result-cell 0's low byte non-zero *and* the guid's first word 0x8000_0000.
fn get_item_raw(natives: &Natives, hashes: &[u64; 10], inv: u32, guid: &[u32; 4]) -> Option<(Item, [u32; 64])> {
    let mut key = [0u32; 16];
    key[..4].copy_from_slice(guid);
    let mut out = [0u32; 64];
    let mut res = [0u64; 4];
    // SAFETY: script thread; `key`/`out` outlive the call; the native only reads.
    let ok = unsafe {
        natives.invoke(
            hashes[GET_ITEM],
            &[u64::from(inv), key.as_ptr() as u64, out.as_mut_ptr() as u64, 0],
            &mut res,
        )
    };
    (ok && res[0] & 0xff != 0 && out[0] == 0x8000_0000).then(|| (item_of(&out), out))
}

/// The children of `guid`, at most 1024 (Pandamart's bound). A child is present
/// while the call answers and the returned guid starts 0x8000_0000; the first
/// miss ends the run.
fn children(natives: &Natives, hashes: &[u64; 10], inv: u32, guid: &[u32; 4]) -> Vec<Item> {
    let mut all = Vec::new();
    for index in 0..1024u64 {
        let mut key = [0u32; 16];
        key[..4].copy_from_slice(guid);
        let mut out = [0u32; 64];
        let mut res = [0u64; 4];
        // SAFETY: script thread; buffers outlive the call; read-only.
        let ok = unsafe {
            natives.invoke(
                hashes[ITEM_CHILD],
                &[u64::from(inv), key.as_ptr() as u64, index, out.as_mut_ptr() as u64],
                &mut res,
            )
        };
        if !ok || res[0] & 0xff == 0 || out[0] != 0x8000_0000 {
            break;
        }
        all.push(item_of(&out));
    }
    all
}

/// The guid of the child of `parent` whose item id is `id` in slot `slot`, if
/// present — the title's own id+slot → guid lookup (Pandamart `places()`).
fn find_child(natives: &Natives, hashes: &[u64; 10], inv: u32, parent: &[u32; 4], id: u32, slot: u32) -> Option<[u32; 4]> {
    let mut key = [0u32; 16];
    key[..4].copy_from_slice(parent);
    let mut out = [0u32; 64];
    let mut res = [0u64; 4];
    // SAFETY: script thread; buffers outlive the call; read-only.
    let ok = unsafe {
        natives.invoke(
            hashes[GUID_FROM_ITEMID],
            &[u64::from(inv), key.as_ptr() as u64, u64::from(id), u64::from(slot), out.as_mut_ptr() as u64],
            &mut res,
        )
    };
    (ok && res[0] & 0xff != 0 && out[0] == 0x8000_0000).then(|| [out[0], out[1], out[2], out[3]])
}

/// Words `from..to` of a raw record, space-separated hex.
fn raw_words(out: &[u32; 64], from: usize, to: usize) -> String {
    out[from..to].iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ")
}


/// The read-only foundation pass: memory sanity, the per-archetype capacity
/// model (Phase A), and the inventory handle + owned-garage counts (Phase B).
/// Returns the log lines and the inventory handle (0 if not resolved yet).
///
/// # Safety contract
/// Runs on the title's script thread (the mod's `tick`), so `natives.invoke` is
/// valid; `image` is the title base. All calls are additionally fault-guarded by
/// the caller.
fn probe_basics(natives: &Natives, mem: &Memory, image: usize, hashes: &[u64; 10]) -> (Vec<String>, u32) {
    let mut out = Vec::new();

    // Memory-access sanity: the item-database global pointer and its table.
    // SAFETY: reading plain integers; any bit pattern is a valid inhabitant.
    let db_base = unsafe { mem.read_val::<usize>(image.wrapping_add(ITEM_DB_BASE)) };
    match db_base {
        Some(base) => {
            let mut line = format!("mem: item-db global [{:#x}] = {base:#x}", image.wrapping_add(ITEM_DB_BASE));
            if base != 0 {
                // SAFETY: as above.
                if let Some(table) = unsafe { mem.read_val::<usize>(base.wrapping_add(0x18)) } {
                    // SAFETY: as above.
                    let count = unsafe { mem.read_val::<u16>(base.wrapping_add(0x20)) }.unwrap_or(0);
                    line += &format!(", table {table:#x}, count {count}");
                }
            }
            out.push(line);
        }
        None => out.push("mem: item-db global unreadable".to_owned()),
    }

    // Phase A: the capacity model the title itself reports, per garage archetype.
    let mut db_ready = false;
    for (arch, name, _expected) in GARAGES {
        let mut info = [0u64; 96];
        let mut res = [0u64; 4];
        let called =
            // SAFETY: script thread; `info`/`res` outlive the call; the native only reads.
            unsafe { natives.invoke(hashes[ITEM_INFO], &[u64::from(arch), info.as_mut_ptr() as u64, 0], &mut res) };
        let ok = res[0] & 0xff;
        out.push(format!("{name} {arch:#010x}: invoke={called} ok={ok:#x} info[..8]={:x?}", &info[..8]));
        if ok == 0 {
            continue;
        }
        db_ready = true;
        let cat = info[1] as u32;
        let mut r = [0u64; 4];
        // SAFETY: as above.
        let _ = unsafe { natives.invoke(hashes[FITS_COUNT], &[u64::from(cat), 0], &mut r) };
        let fits = r[0] as u32;
        let mut r2 = [0u64; 4];
        // SAFETY: as above.
        let _ = unsafe { natives.invoke(hashes[HAS_COUNT], &[u64::from(cat), 0], &mut r2) };
        let has = r2[0] as u32;
        out.push(format!("  category {cat:#010x}: fits={fits} has={has}"));
        for i in 0..fits.min(4) {
            let mut so = [0u64; 16];
            let mut sr = [0u64; 4];
            // SAFETY: as above; `so` is larger than the slot-info record.
            let _ = unsafe { natives.invoke(hashes[FITS_INFO], &[u64::from(cat), u64::from(i), so.as_mut_ptr() as u64, 0], &mut sr) };
            let id = so[0] as u32;
            out.push(format!("  fits slot {i}: {id:#010x} ({})", slot_name(id)));
        }
    }
    if !db_ready {
        out.push("item database not ready yet (ok=0); will retry".to_owned());
        return (out, 0);
    }

    // Phase B: the player's inventory handle and owned-garage counts.
    let mut ped = [0u64; 4];
    // SAFETY: script thread; PLAYER_PED_ID takes no args.
    let _ = unsafe { natives.invoke(hashes[PLAYER_PED], &[], &mut ped) };
    let mut inv_res = [0u64; 4];
    // SAFETY: script thread; the inventory id is derived from the ped handle.
    let _ = unsafe { natives.invoke(hashes[INV_FROM_PED], &[ped[0], ped[1]], &mut inv_res) };
    let inv = inv_res[0] as u32;
    out.push(format!("player ped {:#x}/{:#x} -> inventory {inv:#x}", ped[0], ped[1]));
    for (arch, name, _) in GARAGES {
        let mut c = [0u64; 4];
        // SAFETY: script thread; a count query only.
        let _ = unsafe { natives.invoke(hashes[ITEM_COUNT], &[u64::from(inv), u64::from(arch)], &mut c) };
        out.push(format!("  owned {name} {arch:#010x}: count {}", c[0]));
    }

    (out, inv)
}

/// The live garage-tree pass (Phase C): walk the properties collection down to
/// each real garage and its cars, and dump the raw instance record of one
/// garage_01 and the garage_02. Runs under its own fault guard so a fault here
/// cannot discard the capacity model from `probe_basics`.
///
/// # Safety contract
/// As `probe_basics`: script thread, read-only natives, caller fault-guards.
fn probe_tree(natives: &Natives, hashes: &[u64; 10], inv: u32) -> (Vec<String>, Vec<([u32; 4], u32)>) {
    let mut tree = String::from("garage tree:");
    let mut garages: Vec<([u32; 4], u32)> = Vec::new();

    // The properties collection: this save's fallback GUID first, else
    // found by item id + slot from the top of the inventory (Pandamart
    // `places()`: top = zero-parent + (0x48c58e62, 0xa1212100), then
    // properties = top + (0xbad2e902, 0x7802a00f)).
    let mut props: Option<[u32; 4]> = None;
    let mut via = "not found";
    if let Some((it, _)) = get_item_raw(natives, hashes, inv, &PROPERTIES_CITY) {
        props = Some(it.guid);
        via = "save GUID";
    }
    if props.is_none() {
        if let Some(top) = find_child(natives, hashes, inv, &[0; 4], TOP_ITEM_ID, TOP_ITEM_SLOT) {
            if let Some(p) = find_child(natives, hashes, inv, &top, PROPERTIES_ITEM_ID, PROPERTIES_ITEM_SLOT) {
                props = Some(p);
                via = "id+slot";
            }
        }
    }

    match props {
        Some(pg) => {
            tree += &format!(" properties-collection {} ({via})", guid_str(&pg));
            let mut dumped_01 = false;
            let mut dumped_02 = false;
            for property in children(natives, hashes, inv, &pg) {
                for holder in children(natives, hashes, inv, &property.guid) {
                    if holder.slot != SLOT_GARAGE_CONTAINER {
                        continue;
                    }
                    for garage in children(natives, hashes, inv, &holder.guid) {
                        let cars: Vec<Item> = children(natives, hashes, inv, &garage.guid)
                            .into_iter()
                            .filter(|c| c.slot == SLOT_V0 || c.slot == SLOT_V1 || c.slot == SLOT_V2)
                            .collect();
                        let slot_ids: Vec<&str> = cars.iter().map(|c| slot_label(c.slot)).collect();
                        garages.push((garage.guid, garage.id));
                        tree += &format!(
                            "\n  garage {} archetype {:#010x} cars {} [{}]",
                            guid_str(&garage.guid),
                            garage.id,
                            cars.len(),
                            slot_ids.join(","),
                        );
                        for c in &cars {
                            tree += &format!("\n    car {} in {}", guid_str(&c.guid), slot_label(c.slot));
                        }
                        // The raw instance record of the first garage_01 and
                        // of the garage_02 (garage + its holder): the
                        // instance-level difference that sets capacity, if
                        // any, lives in these words.
                        let mut want = false;
                        if garage.id == GARAGE_01 && !dumped_01 {
                            dumped_01 = true;
                            want = true;
                        } else if garage.id == GARAGE_02 && !dumped_02 {
                            dumped_02 = true;
                            want = true;
                        }
                        if want {
                            for (what, g) in [("holder", &holder.guid), ("garage", &garage.guid)] {
                                if let Some((_, raw)) = get_item_raw(natives, hashes, inv, g) {
                                    tree += &format!("\n    {what} record: {}", raw_words(&raw, 0, 48));
                                }
                            }
                        }
                    }
                }
            }
        }
        None => tree += " properties-collection NOT FOUND (save-specific root differs; needs a live-guid pass)",
    }
    (vec![tree], garages)
}

/// Space-separated lowercase hex of `len` bytes at `addr` (IDA pattern style),
/// or a placeholder when the range is unreadable.
fn hex_at(mem: &Memory, addr: usize, len: usize) -> String {
    let mut buf = vec![0u8; len];
    if !mem.read(addr, &mut buf) {
        return "<unreadable>".to_owned();
    }
    buf.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

/// `count` little-endian u64 words at `addr` (to spot pointers), or a placeholder.
fn u64_at(mem: &Memory, addr: usize, count: usize) -> String {
    let mut buf = vec![0u8; count * 8];
    if !mem.read(addr, &mut buf) {
        return "<unreadable>".to_owned();
    }
    let mut s = String::new();
    for i in 0..count {
        let w = u64::from_le_bytes(buf[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]));
        s.push_str(&format!("{w:016x} "));
    }
    s
}

/// `count` little-endian u32 words at `addr`, or a placeholder.
fn u32_at(mem: &Memory, addr: usize, count: usize) -> String {
    let mut buf = vec![0u8; count * 4];
    if !mem.read(addr, &mut buf) {
        return "<unreadable>".to_owned();
    }
    let mut s = String::new();
    for i in 0..count {
        let w = u32::from_le_bytes(buf[i * 4..i * 4 + 4].try_into().unwrap_or([0; 4]));
        s.push_str(&format!("{w:08x} "));
    }
    s
}

/// `count` little-endian f32 values at `addr` (to spot coordinates), or a placeholder.
fn f32_at(mem: &Memory, addr: usize, count: usize) -> String {
    let mut buf = vec![0u8; count * 4];
    if !mem.read(addr, &mut buf) {
        return "<unreadable>".to_owned();
    }
    let mut s = String::new();
    for i in 0..count {
        let w = u32::from_le_bytes(buf[i * 4..i * 4 + 4].try_into().unwrap_or([0; 4]));
        s.push_str(&format!("{:.3} ", f32::from_bits(w)));
    }
    s
}

/// A u32 as an IDA-style little-endian hex pattern ("35 fa 55 22").
fn u32_pat(v: u32) -> String {
    format!("{:02x} {:02x} {:02x} {:02x}", v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff, (v >> 24) & 0xff)
}

/// A u32 as a big-endian hex pattern ("22 55 fa 35"), for stores that byte-swap.
fn u32_pat_be(v: u32) -> String {
    format!("{:02x} {:02x} {:02x} {:02x}", (v >> 24) & 0xff, (v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff)
}

/// A u64 as a little-endian 8-byte hex pattern, to find the catalog's
/// (hash << 32 | archetype) qword that ITEMDATABASE_FILLOUT_ITEM_INFO returns.
fn u64_pat(v: u64) -> String {
    let mut s = String::new();
    for i in 0..8 {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{:02x}", (v >> (i * 8)) & 0xff));
    }
    s
}



/// Memory reconnaissance: where do the garage item records and the parking-spot
/// data live? Read-only. This host has no PengVIn memory-region API (ABI 1.6,
/// confirmed absent), but the mod runs inside the title's Linux process, so it
/// reads its own `/proc/self/maps` to enumerate every mapped region. GPU
/// mappings (`/dev/dri`, space-padded by the kernel) are skipped; it dumps the
/// item-db object/table directly (a known heap pointer) plus catalog-entry
/// samples, and scans heap+image+the real file mappings for the catalog
/// `(hash << 32 | archetype)` qword the natives return, the archetype id in
/// both byte orders, and a guid word as a canary. No writes, so the probe
/// cannot perturb the inventory or the save.
///
/// # Safety contract
/// Script thread; `mem`/`next` are host handles valid here. All host calls are
/// additionally fault-guarded by the caller.
fn probe_memory(
    mem: &Memory,
    next: &NativesExt,
    image: usize,
    image_size: u32,
    garages: &[([u32; 4], u32)],
) -> Vec<String> {
    let mut out = Vec::new();

    // Availability of the scan tools.
    let nex = next.count();
    out.push(format!(
        "mem-scan: natives_ext count {nex} -> find_pattern_all {}",
        if nex > 0 { "available" } else { "UNSUPPORTED" }
    ));

    // Dump the item-db structure directly (no scan): the global at
    // image+ITEM_DB_BASE points at the item-db object; +0x18 is the catalog
    // table, +0x20 its count. Dumping the object and table head as words shows
    // the catalog layout and any pointers toward the instance store /
    // real-estate data, which the blind scan could not locate.
    let db_glob_addr = image.wrapping_add(ITEM_DB_BASE);
    // SAFETY: reading plain integers; any bit pattern is a valid inhabitant.
    if let Some(db) = unsafe { mem.read_val::<usize>(db_glob_addr) }.filter(|d| *d != 0) {
        out.push(format!("itemdb: global @{db_glob_addr:#x} -> object {db:#x}"));
        out.push(format!("itemdb: object u64[0..32]: {}", u64_at(mem, db, 32)));
        // SAFETY: as above.
        if let Some(table) = unsafe { mem.read_val::<usize>(db.wrapping_add(0x18)) } {
            // SAFETY: as above.
            let count = unsafe { mem.read_val::<u16>(db.wrapping_add(0x20)) }.unwrap_or(0);
            out.push(format!("itemdb: table {table:#x} count {count}"));
            out.push(format!("itemdb: table u32[0..40]: {}", u32_at(mem, table, 40)));
            out.push(format!("itemdb: table u64[0..20]: {}", u64_at(mem, table, 20)));
            // Catalog-entry samples: the table head interleaves bucket pointers
            // with small integers; dump the target of each pointer-like word to
            // reveal the entry layout (where an archetype / bay count would live).
            let mut dumped = 0usize;
            for i in 0..96usize {
                if dumped >= 6 {
                    break;
                }
                // SAFETY: reading plain integers; any bit pattern is a valid inhabitant.
                let Some(w) = (unsafe { mem.read_val::<u64>(table.wrapping_add(i * 8)) }) else { continue };
                if w <= 0x1_0000_0000 || !mem.is_readable(w as usize, 64) {
                    continue;
                }
                out.push(format!("itemdb: table[{i}] -> {w:#x}: {}", u32_at(mem, w as usize, 16)));
                dumped += 1;
            }
        }
    } else {
        out.push("itemdb: global unreadable/zero".to_owned());
    }

    // Enumerate the process memory map. This host has no PengVIn region API,
    // but /proc/self/maps is the ground truth for the Linux process the mod
    // lives in. Classify each readable region: "image" (the title's own
    // mapping), "heap" (anonymous/private), or "file" (a mapped file, e.g. a
    // library or an asset archive).
    const SCAN_MIN: usize = 0x1000;
    const SCAN_MAX: usize = 0x4000_0000; // skip >1GiB runs (sparse VA, not data)
    let image_end = image.wrapping_add(image_size as usize);
    struct Region {
        start: usize,
        len: usize,
        cat: &'static str,
        name: String,
    }
    let mut regions: Vec<Region> = Vec::new();
    let mut skipped = 0usize;
    let maps = match std::fs::read_to_string("/proc/self/maps") {
        Ok(m) => m,
        Err(e) => {
            out.push(format!("mem-scan: cannot read /proc/self/maps ({e}); cannot enumerate memory"));
            return out;
        }
    };
    for line in maps.lines() {
        // "start-end perms offset dev inode pathname?" — the pathname can hold
        // spaces, so splitn keeps everything after the inode as one piece.
        let mut it = line.splitn(6, ' ');
        let Some(range) = it.next() else { continue };
        let Some(perms) = it.next() else { continue };
        let _ = it.next(); // offset
        let _ = it.next(); // dev
        let _ = it.next(); // inode
        // The kernel right-pads special pathnames (`/dev/dri/...`, `/dmabuf:`)
        // with leading spaces inside the field, so trim before classifying or
        // the `/dev/` skip misses them and 25 GB of GPU memory eats the budget.
        let pathname = it.next().map(str::trim).filter(|p| !p.is_empty()).unwrap_or("");
        if !perms.starts_with('r') {
            skipped += 1;
            continue;
        }
        let mut rp = range.splitn(2, '-');
        let (Some(s), Some(e)) = (rp.next(), rp.next()) else { continue };
        let (Ok(start), Ok(end)) = (usize::from_str_radix(s, 16), usize::from_str_radix(e, 16)) else {
            continue;
        };
        if end <= start {
            continue;
        }
        let len = end - start;
        if len < SCAN_MIN || len > SCAN_MAX {
            continue;
        }
        let (cat, name);
        if start < image_end && end > image {
            cat = "image";
            name = String::new();
        } else if pathname.is_empty() {
            cat = "heap";
            name = String::new();
        } else if pathname.starts_with("/dev/") {
            skipped += 1; // GPU/device mapping: not useful, unsafe to scan
            continue;
        } else {
            cat = "file";
            name = pathname.to_owned();
        }
        regions.push(Region { start, len, cat, name });
    }

    // Report what the file mappings are (they dominate the address space), so
    // an asset archive can be told from a library and the scan targeted.
    let mut by_name: std::collections::BTreeMap<&str, (usize, u64)> = std::collections::BTreeMap::new();
    for r in &regions {
        if r.cat == "file" {
            let e = by_name.entry(r.name.as_str()).or_insert((0, 0));
            e.0 += 1;
            e.1 += r.len as u64;
        }
    }
    let mut names: Vec<(&str, usize, u64)> = by_name.into_iter().map(|(n, (c, b))| (n, c, b)).collect();
    names.sort_by(|a, b| b.2.cmp(&a.2));
    let file_count = regions.iter().filter(|r| r.cat == "file").count();
    out.push(format!("mem-scan: {file_count} file mappings, {} distinct; top 20 by bytes:", names.len()));
    for (n, c, b) in names.iter().take(20) {
        out.push(format!("    {b:#x} bytes / {c} region(s): {n}"));
    }

    // Scan order: heap first (instance/runtime data), then image (code + static
    // data), then file mappings biggest-first (the large archives are the only
    // file mappings worth a bounded budget).
    let rank = |c: &str| -> u8 {
        match c {
            "heap" => 0,
            "image" => 1,
            _ => 2,
        }
    };
    regions.sort_by(|a, b| {
        let ra = rank(a.cat);
        let rb = rank(b.cat);
        ra.cmp(&rb).then_with(|| {
            if ra == 2 {
                b.len.cmp(&a.len) // files: biggest first
            } else {
                a.start.cmp(&b.start) // heap/image: address order
            }
        })
    });

    let scannable_total: u64 = regions.iter().map(|r| r.len as u64).sum();
    let mut cat_count = [0usize; 3];
    let mut cat_bytes = [0u64; 3];
    for r in &regions {
        let i = match r.cat {
            "heap" => 0,
            "image" => 1,
            _ => 2,
        };
        cat_count[i] += 1;
        cat_bytes[i] += r.len as u64;
    }
    out.push(format!(
        "mem-scan: {} regions; heap {} ({:#x} B), image {} ({:#x} B), file {} ({:#x} B); {} skipped",
        regions.len(),
        cat_count[0],
        cat_bytes[0],
        cat_count[1],
        cat_bytes[1],
        cat_count[2],
        cat_bytes[2],
        skipped
    ));

    // Anchors: the placed garages.
    out.push(format!("mem-scan: garage anchors ({}):", garages.len()));
    for (g, arch) in garages {
        out.push(format!("    {} archetype {arch:#010x}", guid_str(g)));
    }

    if nex == 0 {
        out.push("mem-scan: find_pattern_all unsupported; skipping scans".to_owned());
        return out;
    }

    // Scanner sanity: read 16 bytes from a known-readable image address and find
    // them again — proves find_pattern_all reads title memory correctly. (The PE
    // MZ header is not necessarily at title_base on this translated image, so we
    // verify against bytes we actually read, not a guessed header.)
    let sanity_base = image.wrapping_add(0x2000);
    if mem.is_readable(sanity_base, 16) {
        let mut buf = [0u8; 16];
        if mem.read(sanity_base, &mut buf) {
            let pat: Vec<String> = buf.iter().map(|b| format!("{b:02x}")).collect();
            let pat = pat.join(" ");
            let win = 0x10000.min(image_size as usize);
            let (hits, n) = next.find_pattern_all(image, win, &pat, 8);
            let hs: Vec<String> = hits.iter().map(|a| format!("{a:#x}")).collect();
            out.push(format!("mem-scan: sanity 16B @{sanity_base:#x} '{pat}': {n} hit(s) {hs:?} (expect >=1)"));
        } else {
            out.push("mem-scan: sanity read failed".to_owned());
        }
    } else {
        out.push("mem-scan: sanity address unreadable; skipped".to_owned());
    }

    // Name hashes, to test whether the catalog keys on the archetype id or on a
    // separate name hash (which would explain the bare-id scan coming up empty).
    out.push(format!(
        "namehash: joaat(garage_01)={:08x} vs archetype {GARAGE_01:08x}; joaat(garage_02)={:08x} vs {GARAGE_02:08x}; joaat(garage_03)={:08x} vs {GARAGE_03:08x}",
        joaat(b"garage_01"),
        joaat(b"garage_02"),
        joaat(b"garage_03"),
    ));

    // Anchors. The bare archetype u32 came up empty last run, so the item
    // database evidently does not store it as a raw little-endian word. These
    // anchors try the encodings that could still be present:
    //  * the (hash << 32 | archetype) qword ITEMDATABASE_FILLOUT_ITEM_INFO
    //    returns (info[0]); if a catalog entry stores that qword, the hit is the
    //    patch target, and `wide` dumps the whole entry around it. garage_02's
    //    qword is the two-bay reference — what a capacity patch must produce.
    //  * the archetype id big-endian, in case the catalog byte-swaps.
    //  * a placed garage's guid word, as a canary that scanning still works.
    struct Anchor {
        label: &'static str,
        pat: String,
        cap: usize,
        show: usize,
        wide: bool,
        total: usize,
        shown: usize,
    }
    let mut anchors: Vec<Anchor> = vec![
        // info[0] qwords from ITEMDATABASE_FILLOUT_ITEM_INFO (build 1.0.2.1).
        Anchor { label: "infoq_garage_01", pat: u64_pat(0xd7f9_1895_b614_395b), cap: 64, show: 4, wide: true, total: 0, shown: 0 },
        Anchor { label: "infoq_garage_02", pat: u64_pat(0x2c2b_c0d9_87d5_5cde), cap: 64, show: 4, wide: true, total: 0, shown: 0 },
        Anchor { label: "id01_le", pat: u32_pat(GARAGE_01), cap: 256, show: 6, wide: false, total: 0, shown: 0 },
        Anchor { label: "id01_be", pat: u32_pat_be(GARAGE_01), cap: 256, show: 6, wide: false, total: 0, shown: 0 },
        Anchor { label: "id02_le", pat: u32_pat(GARAGE_02), cap: 256, show: 6, wide: false, total: 0, shown: 0 },
        Anchor { label: "id02_be", pat: u32_pat_be(GARAGE_02), cap: 256, show: 6, wide: false, total: 0, shown: 0 },
        // Spot canary: every garage has a slotid_vehicle_0 point. The save stores
        // slot ids raw, so if the in-memory spot structure is reachable (and the
        // newly-covered [heap] holds it) this hits many times; a lone hit is just
        // the random 4-byte coincidence in 4.5 GiB.
        Anchor { label: "slotid_vehicle_0", pat: u32_pat(SLOT_V0), cap: 512, show: 4, wide: false, total: 0, shown: 0 },
    ];
    if let Some((g, _)) = garages.first() {
        anchors.push(Anchor { label: "guid_word3", pat: u32_pat(g[3]), cap: 64, show: 2, wide: false, total: 0, shown: 0 });
    }

    // Bounded scan, region-outer / anchor-inner. GPU mappings are now skipped,
    // so heap+image+the real file mappings (~4.3 GiB) fit; 5 GiB covers them all.
    let mut budget: u64 = scannable_total.min(5 * 1024 * 1024 * 1024);
    let mut scanned = 0usize;
    for r in &regions {
        if budget == 0 {
            out.push(format!("mem-scan: byte budget exhausted after {scanned} regions; stopping"));
            break;
        }
        let take = r.len.min(budget as usize);
        budget -= take as u64;
        if !mem.is_readable(r.start, take) {
            continue;
        }
        scanned += 1;
        for a in anchors.iter_mut() {
            let (hits, n) = next.find_pattern_all(r.start, take, &a.pat, a.cap);
            a.total += n;
            for h in hits {
                if a.shown < a.show {
                    // `wide` anchors (catalog qwords) dump the whole entry around
                    // the hit; narrow anchors dump a small context window.
                    let (start, len) = if a.wide { (h.wrapping_sub(64), 256) } else { (h.wrapping_sub(16), 96) };
                    let loc = if r.name.is_empty() {
                        format!("region {:#x} size {:#x} {}", r.start, r.len, r.cat)
                    } else {
                        format!("region {:#x} size {:#x} file {}", r.start, r.len, r.name)
                    };
                    out.push(format!("mem-scan: {} hit {h:#x} ({loc})", a.label));
                    out.push(format!("    bytes: {}", hex_at(mem, start, len)));
                    out.push(format!("    u64@+0: {}", u64_at(mem, h, 12)));
                    out.push(format!("    f32@+0: {}", f32_at(mem, h, 12)));
                    a.shown += 1;
                }
            }
        }
    }
    for a in &anchors {
        out.push(format!("mem-scan: {} total {} hit(s), showed {}, pattern '{}'", a.label, a.total, a.shown, a.pat));
    }

    out
}

/// The title's owned-count of items with archetype `id`, as a signed word.
fn item_count(natives: &Natives, hashes: &[u64; 10], inv: u32, id: u32) -> i64 {
    let mut c = [0u64; 4];
    // SAFETY: script thread; a count query only.
    let _ = unsafe { natives.invoke(hashes[ITEM_COUNT], &[u64::from(inv), u64::from(id)], &mut c) };
    c[0] as i64
}

/// Anonymous + `[heap]` mappings only — where the title's runtime item store and
/// real-estate structures live. The title image and the file-backed asset
/// archives are skipped: they hold code/data, not the live inventory, and
/// scanning them would dominate the time budget.
#[allow(dead_code)]
fn anon_heap_regions() -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
        return out;
    };
    for line in maps.lines() {
        let mut it = line.splitn(6, ' ');
        let Some(range) = it.next() else { continue };
        let Some(perms) = it.next() else { continue };
        let _ = it.next(); // offset
        let _ = it.next(); // dev
        let _ = it.next(); // inode
        let pathname = it.next().map(str::trim).unwrap_or("");
        if !perms.starts_with('r') {
            continue;
        }
        // Anonymous runtime heap, or the brk `[heap]`; skip named file maps.
        if pathname.is_empty() || pathname == "[heap]" {
            let mut rp = range.splitn(2, '-');
            let (Some(s), Some(e)) = (rp.next(), rp.next()) else { continue };
            let (Ok(start), Ok(end)) = (usize::from_str_radix(s, 16), usize::from_str_radix(e, 16)) else {
                continue;
            };
            if end > start {
                out.push((start, end - start));
            }
        }
    }
    out
}

/// Scan `anon_heap_regions` for `pat`, collecting up to `cap` hit addresses.
#[allow(dead_code)]
fn scan_anon(next: &NativesExt, pat: &str, cap: usize) -> Vec<usize> {
    let mut hits: Vec<usize> = Vec::new();
    for (base, len) in anon_heap_regions() {
        let room = cap.saturating_sub(hits.len()).max(1);
        let (h, _n) = next.find_pattern_all(base, len, pat, room);
        hits.extend(h);
        if hits.len() >= cap {
            break;
        }
    }
    hits.truncate(cap);
    hits
}

/// Store-mapping recon — find where the title *actually* keeps garage archetypes
/// and parking-spot points. The stride-20 `{guid, archetype}` index proved inert
/// (patching it left the natives reporting garage_01), and it is the ONLY place
/// those two words sit adjacent, so the authoritative record is assembled on
/// demand from a columnar or non-adjacent store. Read-only reconnaissance of the
/// anonymous heap, plus one guarded write-test on the ItemIds-column candidates.
///
/// # Safety contract
/// Script thread; reads via `mem`/`next`, plus up to a few guarded u32 writes
/// (each reverted synchronously before returning). The caller fault-guards it.
#[allow(dead_code)]
fn probe_store(
    natives: &Natives,
    mem: &Memory,
    next: &NativesExt,
    hashes: &[u64; 10],
    inv: u32,
    garages: &[([u32; 4], u32)],
) -> Vec<String> {
    let mut out = Vec::new();
    let regions = anon_heap_regions();
    let total: u64 = regions.iter().map(|r| r.1 as u64).sum();
    out.push(format!("store: {} anon/[heap] region(s), {total:#x} B total", regions.len()));
    let Some(&(g, _)) = garages.iter().find(|(_, a)| *a == GARAGE_01) else {
        out.push("store: no placed garage_01; cannot map".to_owned());
        return out;
    };
    out.push(format!("store: test garage {}", guid_str(&g)));

    // S1: every full-guid copy, with wide context. If the store is row-wise with
    // a different stride, or a hash value with the guid at some offset, the
    // surrounding bytes reveal it (parent/slot/count fields, or a guid column).
    let guid_pat: String = g.iter().map(|w| u32_pat(*w)).collect::<Vec<_>>().join(" ");
    let s1 = scan_anon(next, &guid_pat, 64);
    out.push(format!("store: S1 full-guid copies: {} hit(s)", s1.len()));
    for (i, h) in s1.iter().enumerate().take(10) {
        out.push(format!("store: S1[{i}] @ {h:#x}: {}", hex_at(mem, h.wrapping_sub(16), 96)));
        out.push(format!("store: S1[{i}] u64@+0: {}", u64_at(mem, *h, 16)));
    }

    // S2: adjacent guid pairs (columnar Guids column, save-order). Take the test
    // garage and its tree-walk neighbour, both orders.
    if let Some(&(g1, _)) = garages.iter().find(|(x, _)| *x != g) {
        let a: String = g.iter().chain(g1.iter()).map(|w| u32_pat(*w)).collect::<Vec<_>>().join(" ");
        let b: String = g1.iter().chain(g.iter()).map(|w| u32_pat(*w)).collect::<Vec<_>>().join(" ");
        for (label, pat) in [("S2[0->1]", &a), ("S2[1->0]", &b)] {
            let hits = scan_anon(next, pat, 8);
            out.push(format!("store: {label} adjacent guid pair: {} hit(s) (next garage {})", hits.len(), guid_str(&g1)));
            for (i, h) in hits.iter().enumerate().take(3) {
                out.push(format!("store: {label}[{i}] @ {h:#x}: {}", hex_at(mem, h.wrapping_sub(16), 96)));
            }
        }
    }

    // S3: the guid stored as two qwords in swapped order ([g2g3][g0g1]) — the
    // layout the render-side copies used.
    let q0 = (u64::from(g[2]) << 32) | u64::from(g[3]);
    let q1 = (u64::from(g[0]) << 32) | u64::from(g[1]);
    let s3pat = format!("{} {}", u64_pat(q0), u64_pat(q1));
    let s3 = scan_anon(next, &s3pat, 32);
    out.push(format!("store: S3 swapped-qword guid: {} hit(s)", s3.len()));
    for (i, h) in s3.iter().enumerate().take(6) {
        out.push(format!("store: S3[{i}] @ {h:#x}: {}", hex_at(mem, h.wrapping_sub(16), 64)));
    }

    // S4: the ItemIds column — two adjacent garage_01 archetype words. Each hit
    // is a candidate authoritative id; write-test up to four of them (patch ->
    // owned-count -> revert) to see if the count native reads this store.
    let dbl_pat = format!("{} {}", u32_pat(GARAGE_01), u32_pat(GARAGE_01));
    let s4 = scan_anon(next, &dbl_pat, 32);
    out.push(format!("store: S4 doubled garage_01 id: {} hit(s)", s4.len()));
    for (i, h) in s4.iter().enumerate().take(8) {
        out.push(format!("store: S4[{i}] @ {h:#x}: {}", hex_at(mem, h.wrapping_sub(16), 64)));
    }
    let c0 = item_count(natives, hashes, inv, GARAGE_01);
    let c1 = item_count(natives, hashes, inv, GARAGE_02);
    out.push(format!("store: S4 counts before: garage_01 {c0} garage_02 {c1}"));
    let mut tested = 0usize;
    for h in s4.iter().take(6) {
        if tested >= 4 {
            break;
        }
        if !mem.is_readable(*h, 4) {
            continue;
        }
        // SAFETY: writing a valid garage archetype word over the candidate id;
        // reverted immediately below, synchronously, before any further call.
        let ok = unsafe { mem.write(*h, &GARAGE_02.to_le_bytes()) };
        let now = item_count(natives, hashes, inv, GARAGE_01);
        // SAFETY: restoring the original word.
        let rev = unsafe { mem.write(*h, &GARAGE_01.to_le_bytes()) };
        out.push(format!(
            "store: S4 write-test @ {h:#x}: ok={ok} count01 {c0}->{now} revert={rev} {}",
            if now != c0 { "<-- COUNT MOVED: authoritative!" } else { "(count unchanged)" }
        ));
        tested += 1;
    }
    out.push(format!("store: S4 counts after tests: garage_01 {} garage_02 {}", item_count(natives, hashes, inv, GARAGE_01), item_count(natives, hashes, inv, GARAGE_02)));

    // S5: pointer dump around the stride-20 index record. A header or bucket
    // pointer here would lead straight to the real store.
    let rec_pat: String = g.iter().map(|w| u32_pat(*w)).chain(std::iter::once(u32_pat(GARAGE_01))).collect::<Vec<_>>().join(" ");
    if let Some(rec) = scan_anon(next, &rec_pat, 1).first().copied() {
        out.push(format!("store: S5 index record @ {rec:#x}; u64 words -64..+64 around it:"));
        out.push(format!("store: S5 before: {}", u64_at(mem, rec.wrapping_sub(64), 8)));
        out.push(format!("store: S5 after: {}", u64_at(mem, rec, 16)));
    } else {
        out.push("store: S5 index record not found".to_owned());
    }

    // S6: the real-estate spot structure. Every garage has a slotid_vehicle_0
    // point; a wide dump with f32 coords maps the point layout (position /
    // heading) that a second slotid_vehicle_1 injection must extend.
    let s6 = scan_anon(next, &u32_pat(SLOT_V0), 12);
    out.push(format!("store: S6 slotid_vehicle_0: {} hit(s)", s6.len()));
    for (i, h) in s6.iter().enumerate().take(6) {
        out.push(format!("store: S6[{i}] @ {h:#x}: {}", hex_at(mem, h.wrapping_sub(32), 128)));
        out.push(format!("store: S6[{i}] u32@+0: {}", u32_at(mem, *h, 32)));
        out.push(format!("store: S6[{i}] f32@+0: {}", f32_at(mem, *h, 24)));
    }

    out
}

/// One readable mapping, classified for the census: 0 = anonymous/`[heap]`,
/// 1 = title image, 2 = file-backed.
#[allow(dead_code)]
struct CensusRegion {
    start: usize,
    len: usize,
    cat: u8,
    name: String,
}

/// Classify every readable mapping in the process, skipping GPU/device maps and
/// degenerate ranges. Heap first (address order), then image, then files
/// biggest-first, so the byte budget covers the live data before the archives.
fn census_regions(image: usize, image_size: u32) -> Vec<CensusRegion> {
    let mut out = Vec::new();
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
        return out;
    };
    let image_end = image.wrapping_add(image_size as usize);
    for line in maps.lines() {
        let mut it = line.splitn(6, ' ');
        let Some(range) = it.next() else { continue };
        let Some(perms) = it.next() else { continue };
        let _ = it.next(); // offset
        let _ = it.next(); // dev
        let _ = it.next(); // inode
        let pathname = it.next().map(str::trim).filter(|p| !p.is_empty()).unwrap_or("");
        if !perms.starts_with('r') {
            continue;
        }
        if pathname.starts_with("/dev/") || pathname.starts_with("/dmabuf") {
            continue;
        }
        let mut rp = range.splitn(2, '-');
        let (Some(s), Some(e)) = (rp.next(), rp.next()) else { continue };
        let (Ok(start), Ok(end)) = (usize::from_str_radix(s, 16), usize::from_str_radix(e, 16)) else {
            continue;
        };
        if end <= start {
            continue;
        }
        let len = end - start;
        if len < 0x1000 || len > 0x4000_0000 {
            continue;
        }
        let (cat, name) = if start < image_end && end > image {
            (1, String::new())
        } else if pathname.is_empty() {
            (0, String::new())
        } else {
            (2, pathname.to_owned())
        };
        out.push(CensusRegion { start, len, cat, name });
    }
    out.sort_by(|a, b| {
        a.cat.cmp(&b.cat).then_with(|| {
            if a.cat == 2 {
                b.len.cmp(&a.len)
            } else {
                a.start.cmp(&b.start)
            }
        })
    });
    out
}

/// Full-process census — read-only. v0.7.0 proved the raw `{guid, archetype}`
/// record blob is NOT in the anonymous heap, and phase-5 showed only 6 of 49
/// `garage_01` id hits. This counts every hit of the garage archetype ids and
/// the vehicle-slot ids across the WHOLE process (heap, image, and file-backed
/// mappings), attributed per region, and dumps context for the most informative
/// ones. It settles two questions: (1) are the native item records backed by a
/// file mapping (a serialized inventory / mmap), and (2) does a catalog field
/// distinguish garage_01/02/03 — which, patched once, would upgrade every
/// garage_01 at once. Plus the spot-array header, for a later injection.
///
/// # Safety contract
/// Script thread; reads only via `mem`/`next`. The caller fault-guards it.
#[allow(dead_code)]
fn probe_census(mem: &Memory, next: &NativesExt, image: usize, image_size: u32) -> Vec<String> {
    let mut out = Vec::new();
    let regions = census_regions(image, image_size);
    let total: u64 = regions.iter().map(|r| r.len as u64).sum();
    out.push(format!("census: {} regions, {total:#x} B total", regions.len()));

    // A hit plus the region it came from, so context dumps can prefer file
    // mappings (a serialized store) over the heap index and code libraries.
    #[derive(Clone)]
    struct Hit {
        addr: usize,
        cat: u8,
        name: String,
    }
    struct Pat {
        label: &'static str,
        pat: String,
        cap: usize,
    }
    let pats = [
        Pat { label: "id01_le", pat: u32_pat(GARAGE_01), cap: 96 },
        Pat { label: "id02_le", pat: u32_pat(GARAGE_02), cap: 48 },
        Pat { label: "slotv0", pat: u32_pat(SLOT_V0), cap: 48 },
        Pat { label: "slotv1", pat: u32_pat(SLOT_V1), cap: 48 },
    ];
    let mut totals = [0usize; 4];
    let mut region_hits: Vec<std::collections::BTreeMap<(u8, String, usize), usize>> =
        vec![Default::default(); 4];
    let mut hits: Vec<Vec<Hit>> = vec![Vec::new(); 4];

    let mut budget: u64 = total.min(5 * 1024 * 1024 * 1024);
    for r in &regions {
        if budget == 0 {
            out.push(format!("census: byte budget exhausted; stopping"));
            break;
        }
        let take = r.len.min(budget as usize);
        budget -= take as u64;
        if !mem.is_readable(r.start, take) {
            continue;
        }
        for (pi, p) in pats.iter().enumerate() {
            let room = p.cap.saturating_sub(hits[pi].len());
            if room == 0 {
                continue;
            }
            let (h, n) = next.find_pattern_all(r.start, take, &p.pat, room);
            totals[pi] += n;
            *region_hits[pi].entry((r.cat, r.name.clone(), r.start)).or_insert(0) += n;
            for a in h {
                hits[pi].push(Hit { addr: a, cat: r.cat, name: r.name.clone() });
            }
        }
    }

    // Per-pattern totals and the regions they fall in.
    for (pi, p) in pats.iter().enumerate() {
        out.push(format!("census: {} total {} hit(s), pattern '{}'", p.label, totals[pi], p.pat));
        let mut rh: Vec<((u8, String, usize), usize)> =
            region_hits[pi].iter().map(|(k, v)| ((k.0, k.1.clone(), k.2), *v)).collect();
        rh.sort_by(|a, b| b.1.cmp(&a.1));
        for ((cat, name, start), n) in rh.iter().take(14) {
            let kind = match cat {
                0 => "heap",
                1 => "image",
                _ => "file",
            };
            let nm = if name.is_empty() { String::new() } else { format!(" {name}") };
            out.push(format!("    {n:>3} in {kind} {start:#x}{nm}"));
        }
    }

    // Context dumps. For each archetype pattern, prefer heap hits (the index and
    // any record blob), then file hits whose name is not a code library (a
    // serialized inventory / mmap would be the authoritative store), then image.
    let is_lib = |n: &str| n.ends_with(".so") || n.ends_with(".dll") || n.ends_with(".exe");
    for pi in [0usize, 1] {
        let p = &pats[pi];
        let heap: Vec<usize> = hits[pi].iter().filter(|h| h.cat == 0).map(|h| h.addr).take(4).collect();
        let file: Vec<usize> = hits[pi].iter().filter(|h| h.cat == 2 && !is_lib(&h.name)).map(|h| h.addr).take(4).collect();
        let image: Vec<usize> = hits[pi].iter().filter(|h| h.cat == 1).map(|h| h.addr).take(4).collect();
        for (tag, addrs) in [("heap", heap), ("file", file), ("image", image)] {
            for a in addrs {
                out.push(format!("census: {} {tag} hit {a:#x}: {}", p.label, hex_at(mem, a.wrapping_sub(16), 96)));
                out.push(format!("census: {} {tag} hit {a:#x} u64@+0: {}", p.label, u64_at(mem, a, 12)));
            }
        }
    }

    // The spot-array header: 192 bytes before the first slotv0 hits, to find the
    // record count / pointers an injection must extend.
    for h in hits[2].iter().take(3) {
        out.push(format!(
            "census: slotv0 pre-header {:#x}: {}",
            h.addr,
            hex_at(mem, h.addr.wrapping_sub(192), 224)
        ));
        out.push(format!("census: slotv0 pre-header {:#x} u64@-192: {}", h.addr, u64_at(mem, h.addr.wrapping_sub(192), 28)));
    }

    out
}

/// Spot-array mapper — read-only. Decodes every real parking-spot record (the
/// 64-byte `{slotid, const pair, template, field, car guid, garage guid, count,
/// hash}` unit), groups them by garage, finds the contiguous array runs, and
/// dumps each run's header/footer plus the lone `slotid_vehicle_1`'s context.
///
/// [DEAD: the spot array proved to be an on-demand view — only 2 of 7 car-holding
/// garages appear, and the contents change every run — so injecting into it
/// cannot change real capacity. Kept for reference; no longer called.]
///
/// # Safety contract
/// Script thread; reads only via `mem`/`next`. The caller fault-guards it.
#[allow(dead_code)]
fn probe_spotmap(mem: &Memory, next: &NativesExt, garages: &[([u32; 4], u32)]) -> Vec<String> {
    let mut out = Vec::new();

    #[derive(Clone)]
    struct Spot {
        addr: usize,
        slot: u32,
        c0: u32,
        c1: u32,
        template: u32,
        f16: u32,
        car: [u32; 4],
        garage: [u32; 4],
        f52: u32,
        hash: u32,
    }
    let is_placed = |g: &[u32; 4]| garages.iter().any(|(x, _)| *x == *g);

    let mut spots: Vec<Spot> = Vec::new();
    for (base, len) in anon_heap_regions() {
        if !mem.is_readable(base, len) {
            continue;
        }
        for (slotid, pat) in [(SLOT_V0, u32_pat(SLOT_V0)), (SLOT_V1, u32_pat(SLOT_V1))] {
            let (hits, _n) = next.find_pattern_all(base, len, &pat, 256);
            for h in hits {
                // Structural validation: the garage guid starts at +36 and every
                // item guid begins `80000000 00000000`.
                // SAFETY: reading plain u32s; any bit pattern is a valid inhabitant.
                let gw = [
                    unsafe { mem.read_val::<u32>(h.wrapping_add(36)) }.unwrap_or(0),
                    unsafe { mem.read_val::<u32>(h.wrapping_add(40)) }.unwrap_or(0),
                ];
                if gw != [0x8000_0000, 0] {
                    continue;
                }
                // SAFETY: reading the record's remaining fields; all plain u32s.
                let rd = |off: usize| unsafe { mem.read_val::<u32>(h.wrapping_add(off)) }.unwrap_or(0);
                let mut car = [0u32; 4];
                let mut garage = [0u32; 4];
                for i in 0..4 {
                    car[i] = rd(20 + i * 4);
                    garage[i] = rd(36 + i * 4);
                }
                spots.push(Spot {
                    addr: h,
                    slot: slotid,
                    c0: rd(4),
                    c1: rd(8),
                    template: rd(12),
                    f16: rd(16),
                    car,
                    garage,
                    f52: rd(52),
                    hash: rd(60),
                });
            }
        }
    }

    out.push(format!("spotmap: {} structurally-valid spot record(s)", spots.len()));
    spots.sort_by_key(|s| s.addr);

    // Per-record decode.
    for (i, s) in spots.iter().enumerate() {
        out.push(format!(
            "spotmap: [{i}] @ {:#x} slot={} tpl={:08x} car={} garage={}{} f16={:08x} f52={} hash={:08x} const={:08x}/{:08x}",
            s.addr,
            if s.slot == SLOT_V0 { "v0" } else { "v1" },
            s.template,
            guid_str(&s.car),
            guid_str(&s.garage),
            if is_placed(&s.garage) { " [placed]" } else { " [OTHER]" },
            s.f16,
            s.f52,
            s.hash,
            s.c0,
            s.c1,
        ));
    }

    // Contiguous stride-64 runs (the array). A run breaks when the next record
    // is not exactly 64 bytes past the previous.
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut prev: Option<usize> = None;
    for s in &spots {
        match prev {
            Some(p) if s.addr.wrapping_sub(p) == 64 => cur.push(s.addr),
            _ => {
                if !cur.is_empty() {
                    runs.push(std::mem::take(&mut cur));
                }
                cur.push(s.addr);
            }
        }
        prev = Some(s.addr);
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    out.push(format!("spotmap: {} contiguous stride-64 run(s)", runs.len()));
    for (ri, run) in runs.iter().enumerate() {
        out.push(format!(
            "spotmap: run[{ri}] {} record(s) {:#x}..{:#x} (span {:#x} B)",
            run.len(),
            run[0],
            run[run.len() - 1] + 64,
            run[run.len() - 1] + 64 - run[0]
        ));
    }

    // Header/footer of the largest run: 256 B before the base and after the end,
    // as u64 words — a count/capacity/pointer header would show here.
    if let Some(run) = runs.iter().max_by_key(|r| r.len()) {
        let base = run[0];
        let end = run[run.len() - 1] + 64;
        out.push(format!("spotmap: largest run header (256 B before {base:#x}) u64@-256: {}", u64_at(mem, base.wrapping_sub(256), 32)));
        out.push(format!("spotmap: largest run footer (256 B after {end:#x}) u64@+0: {}", u64_at(mem, end, 32)));
    }

    // The lone slotid_vehicle_1: full record + context, to copy its shape.
    for s in spots.iter().filter(|s| s.slot == SLOT_V1) {
        out.push(format!("spotmap: vehicle_1 @ {:#x} bytes: {}", s.addr, hex_at(mem, s.addr, 64)));
        out.push(format!("spotmap: vehicle_1 @ {:#x} u32[0..16]: {}", s.addr, u32_at(mem, s.addr, 16)));
        out.push(format!("spotmap: vehicle_1 @ {:#x} context-128: {}", s.addr, hex_at(mem, s.addr.wrapping_sub(128), 128)));
    }

    out
}

/// Native-table recon (read-only). The runtime gate rejects a 2nd car, and the
/// authoritative archetype store is encoded (no raw word anywhere), so the plan
/// is to hook the native boundary instead of patching a store. That needs native
/// handler *addresses*: this pass scans the title image for the known native
/// hashes to locate the image's hash->handler table, and verifies the host's
/// `name_of` reverse lookup. If the table is found and `name_of` works, the next
/// pass can enumerate every native and find the item-mutation / capacity-gate
/// function precisely — no save editing, no guessing.
///
/// # Safety contract
/// Script thread; reads only via `mem`/`next`. The caller fault-guards it.
#[allow(dead_code)]
fn probe_natives(mem: &Memory, next: &NativesExt, image: usize, image_size: u32, hashes: &[u64; 10]) -> Vec<String> {
    let mut out = Vec::new();

    // The host's native census, if it means anything here.
    out.push(format!("nat: natives_ext count = {}", next.count()));

    // Verify the hash->name reverse lookup on the known hashes. Enumeration in
    // the next pass depends on this returning real names, not <none>.
    for (name, h) in NATIVES.iter() {
        match next.name_of(*h) {
            Some(n) => out.push(format!("nat: name_of({h:#018x}) = {n:?} (expect {name})")),
            None => out.push(format!("nat: name_of({h:#018x}) = <none> (expect {name})")),
        }
    }
    let _ = hashes; // the NATIVES consts carry the same hashes; kept for signature symmetry.

    // Image regions only (the table lives in the title's own mapping).
    let image_end = image.wrapping_add(image_size as usize);
    let maps = match std::fs::read_to_string("/proc/self/maps") {
        Ok(m) => m,
        Err(e) => {
            out.push(format!("nat: cannot read /proc/self/maps ({e})"));
            return out;
        }
    };
    struct R {
        start: usize,
        len: usize,
    }
    let mut regions: Vec<R> = Vec::new();
    for line in maps.lines() {
        let mut it = line.splitn(6, ' ');
        let Some(range) = it.next() else { continue };
        let Some(perms) = it.next() else { continue };
        let _ = it.next();
        let _ = it.next();
        let _ = it.next();
        if !perms.starts_with('r') {
            continue;
        }
        let mut rp = range.splitn(2, '-');
        let (Some(s), Some(e)) = (rp.next(), rp.next()) else { continue };
        let (Ok(start), Ok(end)) = (usize::from_str_radix(s, 16), usize::from_str_radix(e, 16)) else {
            continue;
        };
        if end <= start {
            continue;
        }
        let len = end - start;
        if len < 0x1000 || len > 0x4000_0000 {
            continue;
        }
        if start < image_end && end > image {
            regions.push(R { start, len });
        }
    }
    let total_bytes: u64 = regions.iter().map(|r| r.len as u64).sum();
    out.push(format!("nat: {} image region(s), {total_bytes:#x} B", regions.len()));

    // Scan each known hash (8-byte LE). A hit is a table entry (or a code
    // reference); dumping the surrounding qwords reveals the entry layout —
    // whether the handler address sits before/after the hash, and the entry
    // stride, which lets the next pass walk the whole table.
    let mut total = 0usize;
    for (name, h) in NATIVES.iter() {
        let pat: Vec<String> = h.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let pat = pat.join(" ");
        for r in &regions {
            let (hits, n) = next.find_pattern_all(r.start, r.len, &pat, 4);
            total += n;
            for addr in hits {
                // -32 bytes before, 16 words span: catches a {addr, hash} or
                // {hash, addr, ...} entry either way.
                out.push(format!(
                    "nat: {name} {h:#018x} hit @{addr:#x} (region {:#x}+{:#x}, region-total {n}) qwords@-32: {}",
                    r.start,
                    r.len,
                    u64_at(mem, addr.wrapping_sub(32), 16)
                ));
            }
        }
    }
    out.push(format!("nat: total hash-word hits across image: {total}"));
    out
}

/// Record-layout diff (read-only). Dump the full 64-word native item record for
/// the first occupied and the first empty placed garage. Capacity is
/// archetype-driven (garage_01 = 1 bay), but if the record itself carries a bay
/// count, it is the one word constant across both rows (everything else tracks
/// car count) — and a `GET_ITEM` detour patching that word would upgrade bays
/// without touching the encoded store or the save.
///
/// # Safety contract
/// Script thread; reads only via the invoke natives. The caller fault-guards it.
fn probe_records(natives: &Natives, hashes: &[u64; 10], inv: u32) -> Vec<String> {
    let mut out = Vec::new();

    // Locate the properties collection the same way probe_tree does.
    let mut props: Option<[u32; 4]> = None;
    if let Some((it, _)) = get_item_raw(natives, hashes, inv, &PROPERTIES_CITY) {
        props = Some(it.guid);
    }
    if props.is_none() {
        if let Some(top) = find_child(natives, hashes, inv, &[0; 4], TOP_ITEM_ID, TOP_ITEM_SLOT) {
            if let Some(p) = find_child(natives, hashes, inv, &top, PROPERTIES_ITEM_ID, PROPERTIES_ITEM_SLOT) {
                props = Some(p);
            }
        }
    }
    let Some(pg) = props else {
        out.push("records: properties-collection not found".to_owned());
        return out;
    };

    let mut occ: Option<([u32; 4], [u32; 4], [u32; 64])> = None;
    let mut emp: Option<([u32; 4], [u32; 4], [u32; 64])> = None;
    'outer: for property in children(natives, hashes, inv, &pg) {
        for holder in children(natives, hashes, inv, &property.guid) {
            if holder.slot != SLOT_GARAGE_CONTAINER {
                continue;
            }
            for garage in children(natives, hashes, inv, &holder.guid) {
                let cars: Vec<Item> = children(natives, hashes, inv, &garage.guid)
                    .into_iter()
                    .filter(|c| c.slot == SLOT_V0 || c.slot == SLOT_V1 || c.slot == SLOT_V2)
                    .collect();
                let is_emp = cars.is_empty();
                if is_emp && emp.is_none() {
                    if let Some((_, raw)) = get_item_raw(natives, hashes, inv, &garage.guid) {
                        emp = Some((garage.guid, holder.guid, raw));
                    }
                } else if !is_emp && occ.is_none() {
                    if let Some((_, raw)) = get_item_raw(natives, hashes, inv, &garage.guid) {
                        occ = Some((garage.guid, holder.guid, raw));
                    }
                }
                if occ.is_some() && emp.is_some() {
                    break 'outer;
                }
            }
        }
    }

    for (label, entry) in [("occupied", occ.as_ref()), ("empty", emp.as_ref())] {
        match entry {
            Some((g, h, raw)) => out.push(format!(
                "records: {label} garage {} ({} car(s)) holder {} record64: {}",
                guid_str(g),
                if label == "occupied" { 1 } else { 0 },
                guid_str(h),
                raw_words(raw, 0, 64)
            )),
            None => out.push(format!("records: {label} garage not found")),
        }
    }
    out
}

/// Full native enumeration (read-only). `name_of` works and the host knows 6794
/// natives, but there is no index->hash API — so enumerate via the image's
/// registration stubs. Each native handler is preceded by
/// `48 8b 06 48 b9 <hash:8> 48 89 08 eb XX` (mov rax,[rsi]; mov rcx,<hash>;
/// mov [rax],rcx; jmp). Scan the image for the `48 8b 06 48 b9` anchor, read the
/// imm64 hash, validate the `48 89 08` trailer, and name it via `name_of`. The
/// result is the full native name list — grep it for the item-mutation /
/// capacity-gate / garage-slot function to hook, instead of guessing names.
///
/// # Safety contract
/// Script thread; reads only via `mem`/`next`. The caller fault-guards it.
#[allow(dead_code)]
fn probe_enum(mem: &Memory, next: &NativesExt, image: usize, image_size: u32) -> Vec<String> {
    let mut out = Vec::new();

    // Image regions from /proc/self/maps (the stubs live in the title's mapping).
    let image_end = image.wrapping_add(image_size as usize);
    let maps = match std::fs::read_to_string("/proc/self/maps") {
        Ok(m) => m,
        Err(e) => {
            out.push(format!("enum: cannot read /proc/self/maps ({e})"));
            return out;
        }
    };
    struct R {
        start: usize,
        len: usize,
    }
    let mut regions: Vec<R> = Vec::new();
    for line in maps.lines() {
        let mut it = line.splitn(6, ' ');
        let Some(range) = it.next() else { continue };
        let Some(perms) = it.next() else { continue };
        let _ = it.next();
        let _ = it.next();
        let _ = it.next();
        if !perms.starts_with('r') {
            continue;
        }
        let mut rp = range.splitn(2, '-');
        let (Some(s), Some(e)) = (rp.next(), rp.next()) else { continue };
        let (Ok(start), Ok(end)) = (usize::from_str_radix(s, 16), usize::from_str_radix(e, 16)) else {
            continue;
        };
        if end <= start {
            continue;
        }
        let len = end - start;
        if len < 0x1000 || len > 0x4000_0000 {
            continue;
        }
        if start < image_end && end > image {
            regions.push(R { start, len });
        }
    }

    // Scan every image region for the stub anchor.
    const ANCHOR: &str = "48 8b 06 48 b9";
    const PER_REGION_CAP: usize = 4096;
    let mut stubs: Vec<usize> = Vec::new();
    let mut truncated = 0usize;
    for r in &regions {
        let (hits, n) = next.find_pattern_all(r.start, r.len, ANCHOR, PER_REGION_CAP);
        if n > hits.len() {
            truncated += n - hits.len();
        }
        stubs.extend(hits);
    }
    out.push(format!(
        "enum: {} anchor hit(s) across {} image region(s); {} truncated",
        stubs.len(),
        regions.len(),
        truncated
    ));

    // Each anchor: hash = imm64 at +5; trailer `48 89 08` at +13; name it.
    let mut named: Vec<(u64, String, usize)> = Vec::new();
    let mut bad_trailer = 0usize;
    let mut unnamed = 0usize;
    for a in &stubs {
        // SAFETY: reading plain integers; any bit pattern is a valid inhabitant.
        let hash = match unsafe { mem.read_val::<u64>(a.wrapping_add(5)) } {
            Some(h) => h,
            None => continue,
        };
        // SAFETY: as above.
        if let Some(t) = unsafe { mem.read_val::<u32>(a.wrapping_add(13)) } {
            if t & 0x00ff_ffff != 0x08_8948 {
                bad_trailer += 1;
                continue;
            }
        }
        match next.name_of(hash) {
            Some(name) => named.push((hash, name, *a)),
            None => unnamed += 1,
        }
    }
    out.push(format!(
        "enum: {} named native(s); {} bad-trailer; {} unnamed anchor false-positive(s)",
        named.len(),
        bad_trailer,
        unnamed
    ));

    // Dedup by hash, sort by name for a stable, greppable list.
    named.sort_by(|a, b| a.1.cmp(&b.1));
    named.dedup_by(|a, b| a.0 == b.0);
    out.push(format!("enum: total distinct named natives = {}", named.len()));

    // Two targeted groups, dumped in full (bounded): the structural/capacity
    // natives, and the item-mutation natives. These are the hook candidates.
    let structural = ["garage", "slot", "bay", "capacity", "fits", "container", "real_estate", "realestate", "property", "properties"];
    let verbs = ["add", "set", "create", "insert", "move", "place", "assign", "remove", "delete", "store", "put", "transfer", "swap", "replace", "upgrade", "change", "update"];
    let subjects = ["item", "inventory", "vehicle", "garage", "slot", "container", "car"];

    let mut group_a: Vec<&(u64, String, usize)> = Vec::new();
    let mut group_b: Vec<&(u64, String, usize)> = Vec::new();
    for n in &named {
        let lower = n.1.to_ascii_lowercase();
        if structural.iter().any(|k| lower.contains(k)) {
            group_a.push(n);
        } else if verbs.iter().any(|v| lower.contains(v)) && subjects.iter().any(|s| lower.contains(s)) {
            group_b.push(n);
        }
    }

    out.push(format!("enum: === structural/capacity natives ({}) ===", group_a.len()));
    for (h, name, a) in group_a.iter().take(400) {
        out.push(format!("enum:   {name} ({h:#018x}) stub@{a:#x}"));
    }
    out.push(format!("enum: === item-mutation natives ({}) ===", group_b.len()));
    for (h, name, a) in group_b.iter().take(500) {
        out.push(format!("enum:   {name} ({h:#018x}) stub@{a:#x}"));
    }
    out
}

/// Capacity-model confirmation (read-only). Calls the slot/count natives the
/// enumeration surfaced, with several signature guesses, for garage_01/02/03 and
/// a placed garage. The goal: confirm `GET_HAS_SLOT_COUNT(archetype)` returns the
/// bay count (1/2/3) — the native a detour would patch to grant a 2nd bay — and
/// learn the slot-info layout. Real hashes from the v0.11.0 enumeration.
///
/// # Safety contract
/// Script thread; invokes natives only. The caller fault-guards it.
fn probe_capacity(natives: &Natives, inv: u32, garages: &[([u32; 4], u32)]) -> Vec<String> {
    let mut out = Vec::new();
    const HAS_SLOT_COUNT: u64 = 0xa862_88ef_bb6e_af97;
    const HAS_SLOT_INFO: u64 = 0x817c_8930_7564_2f24;
    const MAX_COUNT_IN_SLOT: u64 = 0x1d89_5ab5_17f1_af41;
    const CHILDREN_IN_SLOT_COUNT: u64 = 0x60c5_3aba_fcc1_1b47;
    const DEFAULT_ITEM_SLOT: u64 = 0xa827_e8bd_9bad_4e2c;

    // (archetype u32, FILLOUT info qword, name)
    let kinds: [(u32, u64, &str); 3] = [
        (GARAGE_01, 0xd7f9_1895_b614_395b, "garage_01"),
        (GARAGE_02, 0x2c2b_c0d9_87d5_5cde, "garage_02"),
        (GARAGE_03, 0x3df1_6464_fb90_4456, "garage_03"),
    ];
    for (arch, infoq, aname) in kinds {
        // HAS_SLOT_COUNT: [arch], [arch,0], [infoq] — expect 1/2/3 from the right one.
        let mut r = [0u64; 2];
        let a = unsafe { natives.invoke(HAS_SLOT_COUNT, &[u64::from(arch)], &mut r) };
        out.push(format!("cap: {aname} HAS_SLOT_COUNT [arch]      ok={a} res={:x?}", &r));
        let mut r = [0u64; 2];
        let b = unsafe { natives.invoke(HAS_SLOT_COUNT, &[u64::from(arch), 0], &mut r) };
        out.push(format!("cap: {aname} HAS_SLOT_COUNT [arch,0]    ok={b} res={:x?}", &r));
        let mut r = [0u64; 2];
        let c = unsafe { natives.invoke(HAS_SLOT_COUNT, &[infoq], &mut r) };
        out.push(format!("cap: {aname} HAS_SLOT_COUNT [infoq]     ok={c} res={:x?}", &r));

        // MAX_COUNT_IN_SLOT: [arch], [arch, v0].
        let mut r = [0u64; 2];
        let d = unsafe { natives.invoke(MAX_COUNT_IN_SLOT, &[u64::from(arch)], &mut r) };
        out.push(format!("cap: {aname} MAX_COUNT_IN_SLOT [arch]   ok={d} res={:x?}", &r));
        let mut r = [0u64; 2];
        let e = unsafe { natives.invoke(MAX_COUNT_IN_SLOT, &[u64::from(arch), u64::from(SLOT_V0)], &mut r) };
        out.push(format!("cap: {aname} MAX_COUNT_IN_SLOT [arch,v0] ok={e} res={:x?}", &r));

        // DEFAULT_ITEM_SLOT: [arch].
        let mut r = [0u64; 2];
        let f = unsafe { natives.invoke(DEFAULT_ITEM_SLOT, &[u64::from(arch)], &mut r) };
        out.push(format!("cap: {aname} DEFAULT_ITEM_SLOT [arch]   ok={f} res={:x?}", &r));

        // HAS_SLOT_INFO: [arch, slot_idx, out_ptr, 0] for slot_idx 0..3 — the slot ids.
        for si in 0..3u64 {
            let mut obuf = [0u32; 16];
            let mut r = [0u64; 2];
            let g = unsafe {
                natives.invoke(
                    HAS_SLOT_INFO,
                    &[u64::from(arch), si, obuf.as_mut_ptr() as u64, 0],
                    &mut r,
                )
            };
            out.push(format!(
                "cap: {aname} HAS_SLOT_INFO [{si}] ok={g} res={:x?} out={:08x?}",
                &r,
                &obuf[..6]
            ));
        }
    }

    // CHILDREN_IN_SLOT_COUNT for the first placed garage (structural side).
    if let Some((g, _)) = garages.first() {
        let mut key = [0u32; 16];
        key[..4].copy_from_slice(g);
        let variants: [(&str, Vec<u64>); 3] = [
            ("[inv,guid,v0]", vec![u64::from(inv), key.as_ptr() as u64, u64::from(SLOT_V0)]),
            ("[inv,guid,0]", vec![u64::from(inv), key.as_ptr() as u64, 0u64]),
            ("[inv,guid,v0,0]", vec![u64::from(inv), key.as_ptr() as u64, u64::from(SLOT_V0), 0u64]),
        ];
        for (label, args) in variants {
            let mut r = [0u64; 2];
            let ok = unsafe { natives.invoke(CHILDREN_IN_SLOT_COUNT, &args, &mut r) };
            out.push(format!(
                "cap: placed {} CHILDREN_IN_SLOT_COUNT {label} ok={ok} res={:x?}",
                guid_str(g),
                &r
            ));
        }
    }
    out
}

/// Stub/handler resolution (read-only). For three key hashes, find every image
/// hit of the hash qword and classify each: a registration stub (`48 b9 <hash>
/// 48 89 08 eb XX`, whose jmp target is computed and dumped) or a `.data` table
/// entry (handler address adjacent). Whether the stubs jump to individual
/// handlers or one shared dispatcher decides the detour strategy.
///
/// # Safety contract
/// Script thread; reads only via `mem`/`next`. The caller fault-guards it.
fn probe_stubtarget(mem: &Memory, next: &NativesExt, image: usize, image_size: u32) -> Vec<String> {
    let mut out = Vec::new();
    let image_end = image.wrapping_add(image_size as usize);
    let maps = match std::fs::read_to_string("/proc/self/maps") {
        Ok(m) => m,
        Err(e) => {
            out.push(format!("stubtgt: cannot read /proc/self/maps ({e})"));
            return out;
        }
    };
    struct R {
        start: usize,
        len: usize,
    }
    let mut regions: Vec<R> = Vec::new();
    for line in maps.lines() {
        let mut it = line.splitn(6, ' ');
        let Some(range) = it.next() else { continue };
        let Some(perms) = it.next() else { continue };
        let _ = it.next();
        let _ = it.next();
        let _ = it.next();
        if !perms.starts_with('r') {
            continue;
        }
        let mut rp = range.splitn(2, '-');
        let (Some(s), Some(e)) = (rp.next(), rp.next()) else { continue };
        let (Ok(start), Ok(end)) = (usize::from_str_radix(s, 16), usize::from_str_radix(e, 16)) else {
            continue;
        };
        if end <= start {
            continue;
        }
        let len = end - start;
        if len < 0x1000 || len > 0x4000_0000 {
            continue;
        }
        if start < image_end && end > image {
            regions.push(R { start, len });
        }
    }

    let keys: [(&str, u64); 3] = [
        ("GET_HAS_SLOT_COUNT", 0xa862_88ef_bb6e_af97),
        ("INVENTORY_GET_INVENTORY_ITEM", 0x3b54_6f76_68ff_1710),
        ("PLAYER_PED_ID", 0x6471_f11f_f69d_8a77),
    ];
    for (name, hash) in keys {
        let pat: Vec<String> = hash.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let pat = pat.join(" ");
        let mut hits: Vec<usize> = Vec::new();
        for r in &regions {
            let (h, _n) = next.find_pattern_all(r.start, r.len, &pat, 8);
            hits.extend(h);
        }
        out.push(format!("stubtgt: {name} {hash:#018x}: {} hit(s)", hits.len()));
        for haddr in hits {
            out.push(format!(
                "stubtgt:   hit @{haddr:#x} qwords@-16: {}",
                u64_at(mem, haddr.wrapping_sub(16), 12)
            ));
            // Stub shape: `48 b9` just before the hash, `48 89 08 eb` just after.
            // SAFETY: reading plain integers; any bit pattern is a valid inhabitant.
            let pre = unsafe { mem.read_val::<u16>(haddr.wrapping_sub(2)) }.unwrap_or(0);
            let post = unsafe { mem.read_val::<u32>(haddr.wrapping_add(8)) }.unwrap_or(0);
            if pre == 0xb948 && post & 0x00ff_ffff == 0x08_8948 {
                // jmp `eb XX` at haddr+11, rel8 at haddr+12, target = haddr+13 + sext.
                // SAFETY: as above.
                let rel = unsafe { mem.read_val::<u8>(haddr.wrapping_add(12)) }.unwrap_or(0);
                let target = (haddr.wrapping_add(13) as i64).wrapping_add(rel as i8 as i64) as usize;
                out.push(format!(
                    "stubtgt:   STUB jmp rel8={rel:#04x} -> target {target:#x}; target u32[0..10]: {}",
                    u32_at(mem, target, 10)
                ));
            } else {
                out.push(format!(
                    "stubtgt:   non-stub (pre={pre:#06x} post={post:#010x}) — likely a .data table entry"
                ));
            }
        }
    }
    out
}

struct ProbeMod {
    host: Host,
    hashes: [u64; 10],
    log_path: String,
    last_sig: Mutex<String>,
    started: OnceLock<Instant>,
    last_probe: AtomicU64,
    mem_done: AtomicBool,
    store_done: AtomicBool,
}

impl NativeMod for ProbeMod {
    fn init(host: Host) -> Result<Self, String> {
        // Resolve the natives by name; verify each handler exists in the image.
        let natives = host.natives();
        let mut hashes = [0u64; 10];
        let mut report = Vec::new();
        for (i, (name, fallback)) in NATIVES.iter().enumerate() {
            let resolved = natives.resolve(name);
            let hash = resolved.unwrap_or(*fallback);
            hashes[i] = hash;
            report.push(format!(
                "native {name}: {hash:#018x} resolved={} exists={}",
                resolved.is_some(),
                natives.exists(hash)
            ));
        }

        // Signature switch (v0.13.0): the archive signature check at
        // title_base + 0x8EC200 (`mov al,[rdx+8]; test al,1; sete dl; jmp
        // <open>`) rejects rebuilt archives — the two-car-garages story000.rpf
        // is one. The 8-byte pattern is unique in build 1.0.2.1; `sete dl`
        // (0f 94 c2) at +5 becomes `xor dl,dl; nop` (30 d2 90), so no archive's
        // signature is checked again (vicerpf-modloader's switch, applied in
        // memory before the title's first archive open). Idempotent: the
        // expected bytes are verified first, and an already-patched check is
        // left alone. Harmless with the original archives (they pass anyway).
        {
            let mem = host.memory();
            let ext = host.memory_ext();
            let image = host.title_base();
            let image_size = host.title_image_size() as usize;
            const PAT: &str = "8a 42 08 a8 01 0f 94 c2";
            // The expected RVA window first, then the whole image as fallback.
            let hit = mem
                .find_pattern(image.wrapping_add(0x8EC000), 0x1000, PAT)
                .or_else(|| mem.find_pattern(image, image_size, PAT));
            match hit {
                None => report.push(
                    "sigswitch: check pattern not found; rebuilt archives would be rejected"
                        .to_string(),
                ),
                Some(h) => {
                    let sete = h.wrapping_add(5);
                    let mut cur = [0u8; 3];
                    if !mem.read(sete, &mut cur) {
                        report.push(format!("sigswitch: cannot read check bytes @{sete:#x}"));
                    } else if cur == [0x30, 0xd2, 0x90] {
                        report.push(format!("sigswitch: already patched @{sete:#x}"));
                    } else if cur == [0x0F, 0x94, 0xC2] {
                        let ok = unsafe {
                            ext.patch_live(sete, Some(&[0x0F, 0x94, 0xC2]), &[0x30, 0xD2, 0x90])
                        };
                        report.push(if ok {
                            format!(
                                "sigswitch: patched sete dl -> xor dl,dl @{sete:#x} (image + {:#x})",
                                sete.wrapping_sub(image)
                            )
                        } else {
                            format!("sigswitch: patch_live FAILED @{sete:#x}")
                        });
                    } else {
                        report.push(format!(
                            "sigswitch: unexpected bytes {:02x?} @{sete:#x}; left alone",
                            cur
                        ));
                    }
                }
            }
        }

        // Pick the first writable base dir for the log.
        let mut log_path = String::new();
        let mut file = None;
        for base in [host.mod_dir(), host.data_dir(), "/tmp"] {
            if base.is_empty() {
                continue;
            }
            let cand = format!("{base}/garage-probe.log");
            match OpenOptions::new().create(true).append(true).open(&cand) {
                Ok(f) => {
                    log_path = cand;
                    file = Some(f);
                    break;
                }
                Err(_) => continue,
            }
        }
        match file {
            Some(mut f) => {
                let _ = writeln!(f, "=== 2-garages garage-probe active ===");
                for line in &report {
                    let _ = writeln!(f, "{line}");
                }
                let _ = f.flush();
                *lock(&LOG) = Some(f);
            }
            None => host.log(LogLevel::Warn, "garage-probe: no writable log dir; PengVIn log only"),
        }
        for line in &report {
            host.log(LogLevel::Info, line);
        }
        host.log(LogLevel::Info, &format!("2-garages garage-probe active; logging to {log_path}"));

        Ok(Self {
            host,
            hashes,
            log_path,
            last_sig: Mutex::new(String::new()),
            started: OnceLock::new(),
            last_probe: AtomicU64::new(0),
            mem_done: AtomicBool::new(false),
            store_done: AtomicBool::new(false),
        })
    }

    fn tick(&self, _frame: u32, _dt: f64, player_ready: bool) {
        let now = self.started.get_or_init(Instant::now).elapsed().as_millis() as u64;
        if now.saturating_sub(self.last_probe.load(Ordering::Relaxed)) < PROBE_MS {
            return;
        }
        if !player_ready {
            return;
        }
        self.last_probe.store(now, Ordering::Relaxed);

        let natives = self.host.natives();
        let mem = self.host.memory();
        let image = self.host.title_base();
        let hashes = self.hashes;
        let ext = self.host.memory_ext();

        // Foundation pass (capacity model + inventory handle), under its own
        // fault guard.
        let (mut lines, inv) = match ext.run_guarded(move || probe_basics(&natives, &mem, image, &hashes)) {
            Ok(pair) => pair,
            Err((sig, rip)) => (vec![format!("FAULT: signal {sig:#x} at rip {rip:#x}")], 0),
        };

        // Garage-tree pass, under its own fault guard: a fault here cannot
        // discard the foundation lines above. Also collects the placed garages
        // (guid + archetype) as scan anchors for the memory pass below.
        let mut garages: Vec<([u32; 4], u32)> = Vec::new();
        if inv != 0 {
            match ext.run_guarded(move || probe_tree(&natives, &hashes, inv)) {
                Ok((tree, g)) => {
                    lines.extend(tree);
                    garages = g;
                }
                Err((sig, rip)) => lines.push(format!("tree FAULT: signal {sig:#x} at rip {rip:#x}")),
            }
        }

        // Capacity-model confirmation + stub/handler resolution (run once, after
        // the inventory resolves). The enumeration (v0.11.0) found the capacity
        // natives; this confirms GET_HAS_SLOT_COUNT(archetype) is the bay count
        // and resolves whether the registration stubs jump to individual handlers
        // or a shared dispatcher — the detour blueprint. Gated on inv != 0 so the
        // flag is not consumed before the inventory is ready.
        if inv != 0 && !self.store_done.load(Ordering::Relaxed) {
            self.store_done.store(true, Ordering::Relaxed);
            let next = self.host.natives_ext();
            let image_size = self.host.title_image_size();
            match ext.run_guarded(|| probe_capacity(&natives, inv, &garages)) {
                Ok(clines) => lines.extend(clines),
                Err((sig, rip)) => lines.push(format!("cap FAULT: signal {sig:#x} at rip {rip:#x}")),
            }
            match ext.run_guarded(|| probe_records(&natives, &hashes, inv)) {
                Ok(rlines) => lines.extend(rlines),
                Err((sig, rip)) => lines.push(format!("records FAULT: signal {sig:#x} at rip {rip:#x}")),
            }
            match ext.run_guarded(|| probe_stubtarget(&mem, &next, image, image_size)) {
                Ok(stlines) => lines.extend(stlines),
                Err((sig, rip)) => lines.push(format!("stubtgt FAULT: signal {sig:#x} at rip {rip:#x}")),
            }
        }

        // Memory-recon pass: locate the in-memory item records and parking-spot
        // data. Gated off by default (the scan already found the item index);
        // runs once per session when enabled. Its own fault guard.
        if RUN_MEM_SCAN && !self.mem_done.load(Ordering::Relaxed) && !garages.is_empty() {
            self.mem_done.store(true, Ordering::Relaxed);
            let next = self.host.natives_ext();
            let image_size = self.host.title_image_size();
            match ext.run_guarded(|| probe_memory(&mem, &next, image, image_size, &garages)) {
                Ok(mlines) => lines.extend(mlines),
                Err((sig, rip)) => lines.push(format!("memory FAULT: signal {sig:#x} at rip {rip:#x}")),
            }
        }

        if lines.is_empty() {
            return;
        }

        // Log only when the picture changed (or on the first pass).
        let sig = lines.join("\n");
        {
            let mut last = lock(&self.last_sig);
            if *last == sig {
                return;
            }
            *last = sig.clone();
        }

        let mut guard = lock(&LOG);
        if let Some(f) = guard.as_mut() {
            for line in &lines {
                let _ = writeln!(f, "{line}");
            }
            let _ = f.flush();
        }
        drop(guard);
        for line in &lines {
            self.host.log(LogLevel::Info, line);
        }
    }

    fn shutdown(&self) {
        let mut guard = lock(&LOG);
        if let Some(f) = guard.as_mut() {
            let _ = writeln!(f, "=== 2-garages garage-probe shut down ===");
            let _ = f.flush();
        }
        self.host.log(LogLevel::Info, &format!("2-garages garage-probe shut down; log at {}", self.log_path));
    }
}

/// The log file, opened once in `init` (kept in a static so `tick` can append).
static LOG: Mutex<Option<File>> = Mutex::new(None);

declare_mod!(ProbeMod);