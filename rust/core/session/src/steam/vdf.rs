//! Valve's KeyValues documents: text VDF and binary VDF (`appinfo.vdf`, sharded `appinfo/appinfo_*.vdf`, `shortcuts.vdf`).
use std::collections::{BTreeMap, BTreeSet};

/// How deep objects may nest. Both parsers recurse once per object, so a file nested
/// without limit would overflow the stack; Steam's own files stay under ten.
const MAX_DEPTH: usize = 64;
/// A KeyValues document (Valve's text or binary VDF).
#[derive(Clone, Debug, PartialEq)]
pub enum Vdf {
    Text(String),
    Object(Vec<(String, Vdf)>),
}
impl Vdf {
    /// Parse text VDF leniently, as Vibepollo does: a stray brace or a
    /// missing value never stops the rest of the file.
    pub fn parse(text: &str) -> Self {
        Self::parse_status(text).0
    }

    /// Keep discovery tolerant, but report every recovery to callers deciding
    /// whether the running client is safe to close.
    pub(super) fn parse_status(text: &str) -> (Self, bool) {
        let mut lexer = Lexer {
            complete: true,
            text: text.as_bytes(),
            at: 0,
        };
        (Self::Object(lexer.body(0)), lexer.complete)
    }
    /// A child by key, ignoring case.
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        self.entries()
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value)
    }
    pub fn at(&self, keys: &[&str]) -> Option<&Vdf> {
        keys.iter().try_fold(self, |node, key| node.get(key))
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Object(_) => None,
        }
    }
    pub fn number(&self) -> Option<u64> {
        self.text()?.trim().parse().ok()
    }
    pub fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Self::Object(entries) => entries,
            Self::Text(_) => &[],
        }
    }
}
struct Lexer<'a> {
    complete: bool,
    text: &'a [u8],
    at: usize,
}
impl Lexer<'_> {
    fn space(&mut self) {
        while let Some(&c) = self.text.get(self.at) {
            if c.is_ascii_whitespace() {
                self.at += 1;
            } else if self.text[self.at..].starts_with(b"//") {
                while self.text.get(self.at).is_some_and(|&c| c != b'\n') {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }
    fn token(&mut self) -> Option<String> {
        self.space();
        match self.text.get(self.at)? {
            b'{' | b'}' => None,
            b'"' => {
                self.at += 1;
                let mut out = vec![];
                let mut closed = false;
                while let Some(&c) = self.text.get(self.at) {
                    self.at += 1;
                    match c {
                        b'"' => {
                            closed = true;
                            break;
                        }
                        b'\\' if self.at < self.text.len() => {
                            let escaped = self.text[self.at];
                            self.at += 1;
                            out.push(match escaped {
                                b'n' => b'\n',
                                b't' => b'\t',
                                b'r' => b'\r',
                                other => other,
                            });
                        }
                        _ => out.push(c),
                    }
                }
                self.complete &= closed;
                Some(String::from_utf8_lossy(&out).into_owned())
            }
            _ => {
                let start = self.at;
                while self
                    .text
                    .get(self.at)
                    .is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'{' | b'}'))
                {
                    self.at += 1;
                }
                Some(String::from_utf8_lossy(&self.text[start..self.at]).into_owned())
            }
        }
    }
    /// `depth`: how many objects this one is inside.
    fn body(&mut self, depth: usize) -> Vec<(String, Vdf)> {
        let nested = depth != 0;
        let mut entries = vec![];
        loop {
            self.space();
            let Some(&c) = self.text.get(self.at) else {
                self.complete &= !nested;
                return entries;
            };
            if nested && c == b'}' {
                self.at += 1;
                return entries;
            }
            let Some(key) = self.token() else {
                // A stray brace cannot form a pair; skip it.
                self.complete = false;
                self.at += 1;
                continue;
            };
            self.space();
            if self.text.get(self.at) == Some(&b'{') {
                if depth == MAX_DEPTH {
                    // No file of Steam's nests this deep: what was read is kept.
                    self.complete = false;
                    self.at = self.text.len();
                    return entries;
                }
                self.at += 1;
                entries.push((key, Vdf::Object(self.body(depth + 1))));
            } else if let Some(value) = self.token() {
                entries.push((key, Vdf::Text(value)));
            } else {
                self.complete = false;
                entries.push((key, Vdf::Object(vec![])));
            }
        }
    }
}

/// Number of shard files (`appinfo_00.vdf`..`appinfo_ff.vdf`) in AppInfo v42.
#[cfg(test)]
pub(super) const APPINFO_SHARD_COUNT: u32 = 256;
const APPINFO_V28_MAGIC: u32 = 0x0756_4428;
const APPINFO_V29_MAGIC: u32 = 0x0756_4429;
const APPINFO_V42_MAGIC: u32 = 0x0756_442a;
const V42_HEADER_BYTES: usize = 44;
const V42_INDEX_FIXED_BYTES: usize = 16;
const V42_RECORD_HASH_BYTES: usize = 20;
/// Upper bound on string-table entries so a hostile all-zero 256 MiB file cannot
/// force a multi-gigabyte `Vec<&[u8]>` allocation. Steam's full monolithic table
/// stays well under one million strings; per-shard tables are much smaller.
const MAX_STRING_TABLE_ENTRIES: u32 = 1 << 22;

/// Why a binary app cache file could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AppInfoError {
    UnsupportedFormat { magic: u32 },
    Corrupt { reason: &'static str },
}

/// Valve's `MurmurHash3Uint32` (`fmix32`) shard index (`0x00..=0xff`) for AppInfo v42.
pub(super) fn appinfo_shard(appid: u32) -> u8 {
    let mut h = appid;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    (h & 0xff) as u8
}

/// The shard file name (`appinfo_XX.vdf`) expected to hold `appid` in AppInfo v42.
pub(super) fn appinfo_shard_file_name(appid: u32) -> String {
    format!("appinfo_{:02x}.vdf", appinfo_shard(appid))
}

/// Read the `common` names and types from Steam's binary app cache
/// (`appcache/appinfo.vdf` formats 28/29 or sharded `appcache/appinfo/appinfo_*.vdf`
/// format 42) for the apps in `wanted`.
pub fn appinfo(data: &[u8], wanted: &BTreeSet<u32>) -> BTreeMap<u32, (String, String)> {
    appinfo_entries(data, wanted)
        .into_iter()
        .map(|(app, info)| {
            let common = |key: &str| {
                info.at(&["common", key])
                    .and_then(Vdf::text)
                    .unwrap_or("")
                    .to_owned()
            };
            (app, (common("name"), common("type")))
        })
        .collect()
}
/// The app cache's `appinfo` object of each app in `wanted`.
pub(super) fn appinfo_entries(data: &[u8], wanted: &BTreeSet<u32>) -> BTreeMap<u32, Vdf> {
    parse_appinfo_entries(data, wanted).unwrap_or_default()
}

/// Parse `wanted` from a binary app cache buffer (format 28, 29, or sharded 42),
/// distinguishing unsupported format versions from corrupt or truncated files.
pub(super) fn parse_appinfo_entries(
    data: &[u8],
    wanted: &BTreeSet<u32>,
) -> Result<BTreeMap<u32, Vdf>, AppInfoError> {
    if wanted.is_empty() {
        return Ok(BTreeMap::new());
    }
    let Some(magic) = u32_le(data, 0) else {
        return Err(AppInfoError::Corrupt {
            reason: "truncated appinfo header",
        });
    };
    match magic {
        APPINFO_V42_MAGIC => parse_appinfo_v42(data, wanted),
        APPINFO_V28_MAGIC | APPINFO_V29_MAGIC => parse_appinfo_legacy(data, magic, wanted),
        other if (other & 0xFFFF_FF00) == 0x0756_4400 => {
            Err(AppInfoError::UnsupportedFormat { magic: other })
        }
        _ => Err(AppInfoError::Corrupt {
            reason: "invalid appinfo magic",
        }),
    }
}

fn u32_le(data: &[u8], at: usize) -> Option<u32> {
    let end_at = at.checked_add(4)?;
    Some(u32::from_le_bytes(data.get(at..end_at)?.try_into().ok()?))
}

fn parse_string_table(data: &[u8], start: usize, end: usize, count: u32) -> Option<Vec<&[u8]>> {
    if count > MAX_STRING_TABLE_ENTRIES {
        return None;
    }
    let mut at = start;
    let remaining = end.checked_sub(at)?;
    let mut keys = Vec::with_capacity((count as usize).min(remaining).min(1 << 18));
    for _ in 0..count {
        let length = data.get(at..end)?.iter().position(|b| *b == 0)?;
        let next = at.checked_add(length)?.checked_add(1)?;
        keys.push(&data[at..at + length]);
        at = next;
    }
    Some(keys)
}

fn unwrap_appinfo(mut root: Vdf) -> Vdf {
    if let Vdf::Object(entries) = &mut root
        && let Some(pos) = entries.iter().position(|(key, _)| key == "appinfo")
    {
        root = entries.swap_remove(pos).1;
    }
    root
}

fn parse_appinfo_v42(
    data: &[u8],
    wanted: &BTreeSet<u32>,
) -> Result<BTreeMap<u32, Vdf>, AppInfoError> {
    if data.len() < V42_HEADER_BYTES {
        return Err(AppInfoError::Corrupt {
            reason: "truncated v42 header",
        });
    }
    let shard_index = u32_le(data, 8).unwrap_or(0);
    let shard_count = u32_le(data, 12).unwrap_or(0);
    let app_count = u32_le(data, 16).unwrap_or(0);
    let index_bytes = u32_le(data, 20).unwrap_or(0);
    let string_count = u32_le(data, 24).unwrap_or(0);
    let string_table_bytes = u32_le(data, 28).unwrap_or(0);
    let data_bytes = u32_le(data, 32).unwrap_or(0);

    if shard_count == 0 || shard_index >= shard_count {
        return Err(AppInfoError::Corrupt {
            reason: "invalid shard header",
        });
    }
    let Some(strings_start) = V42_HEADER_BYTES.checked_add(index_bytes as usize) else {
        return Err(AppInfoError::Corrupt {
            reason: "truncated shard sections",
        });
    };
    let Some(data_start) = strings_start.checked_add(string_table_bytes as usize) else {
        return Err(AppInfoError::Corrupt {
            reason: "truncated shard sections",
        });
    };
    let Some(data_end) = data_start.checked_add(data_bytes as usize) else {
        return Err(AppInfoError::Corrupt {
            reason: "truncated shard sections",
        });
    };
    if data_end > data.len() {
        return Err(AppInfoError::Corrupt {
            reason: "truncated shard sections",
        });
    }

    let mut found = BTreeMap::new();
    if app_count == 0 {
        return Ok(found);
    }

    // Index entries have variable length: 16-byte fixed header (appid, data_offset,
    // data_size, summary_size) followed by `summary_size` bytes of summary fields.
    // Parse the string table lazily only if at least one `wanted` app is present.
    let mut keys: Option<Vec<&[u8]>> = None;
    let mut entry_at = V42_HEADER_BYTES;
    for _ in 0..(app_count as usize) {
        let Some(summary_start) = entry_at.checked_add(V42_INDEX_FIXED_BYTES) else {
            return Err(AppInfoError::Corrupt {
                reason: "truncated shard index",
            });
        };
        if summary_start > strings_start {
            return Err(AppInfoError::Corrupt {
                reason: "truncated shard index",
            });
        }
        let app = u32_le(data, entry_at).unwrap_or(0);
        let data_offset = u32_le(data, entry_at + 4).unwrap_or(0) as usize;
        let data_size = u32_le(data, entry_at + 8).unwrap_or(0) as usize;
        let summary_size = u32_le(data, entry_at + 12).unwrap_or(0) as usize;
        let Some(next_entry) = summary_start.checked_add(summary_size) else {
            return Err(AppInfoError::Corrupt {
                reason: "truncated shard index",
            });
        };
        if next_entry > strings_start {
            return Err(AppInfoError::Corrupt {
                reason: "truncated shard index",
            });
        }
        entry_at = next_entry;
        if app == 0 {
            return Err(AppInfoError::Corrupt {
                reason: "zero app ID in shard index",
            });
        }
        if !wanted.contains(&app) {
            continue;
        }
        if data_size <= V42_RECORD_HASH_BYTES
            || data_offset
                .checked_add(data_size)
                .is_none_or(|end| end > data_bytes as usize)
        {
            return Err(AppInfoError::Corrupt {
                reason: "app record out of bounds",
            });
        }
        let table = match keys.as_deref() {
            Some(table) => table,
            None => {
                let Some(parsed) =
                    parse_string_table(data, strings_start, data_start, string_count)
                else {
                    return Err(AppInfoError::Corrupt {
                        reason: "truncated string table",
                    });
                };
                keys.insert(parsed).as_slice()
            }
        };
        let rec_start = data_start + data_offset;
        let vdf_start = rec_start + V42_RECORD_HASH_BYTES;
        let rec_end = rec_start + data_size;
        let digest = ring::digest::digest(
            &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
            &data[vdf_start..rec_end],
        );
        if digest.as_ref() != &data[rec_start..vdf_start] {
            return Err(AppInfoError::Corrupt {
                reason: "app record SHA-1 mismatch",
            });
        }
        let mut cursor = vdf_start;
        let Some(root) = binary_object(data, &mut cursor, rec_end, Some(table), 0) else {
            return Err(AppInfoError::Corrupt {
                reason: "malformed binary VDF record",
            });
        };
        found.insert(app, unwrap_appinfo(root));
        if found.len() == wanted.len() {
            break;
        }
    }
    Ok(found)
}

fn parse_appinfo_legacy(
    data: &[u8],
    magic: u32,
    wanted: &BTreeSet<u32>,
) -> Result<BTreeMap<u32, Vdf>, AppInfoError> {
    let (keys, end, mut at) = match magic {
        APPINFO_V29_MAGIC => {
            // Keys are indices into a string table at the end of the file; borrow raw
            // slices so we never allocate ~300k Strings for entries we do not decode.
            let Some(table) = data
                .get(8..16)
                .and_then(|b| usize::try_from(u64::from_le_bytes(b.try_into().ok()?)).ok())
            else {
                return Err(AppInfoError::Corrupt {
                    reason: "corrupt string table",
                });
            };
            if table < 16 || table > data.len() {
                return Err(AppInfoError::Corrupt {
                    reason: "corrupt string table",
                });
            }
            let Some(count) = u32_le(data, table) else {
                return Err(AppInfoError::Corrupt {
                    reason: "corrupt string table",
                });
            };
            let Some(table_entries_start) = table.checked_add(4) else {
                return Err(AppInfoError::Corrupt {
                    reason: "corrupt string table",
                });
            };
            let Some(keys) = parse_string_table(data, table_entries_start, data.len(), count)
            else {
                return Err(AppInfoError::Corrupt {
                    reason: "corrupt string table",
                });
            };
            (Some(keys), table, 16)
        }
        APPINFO_V28_MAGIC => {
            if data.len() < 8 {
                return Err(AppInfoError::Corrupt {
                    reason: "truncated appinfo header",
                });
            }
            (None, data.len(), 8)
        }
        _ => unreachable!(),
    };
    let mut found = BTreeMap::new();
    while at < end {
        let Some(app) = u32_le(data, at) else {
            return Err(AppInfoError::Corrupt {
                reason: "truncated app entry header",
            });
        };
        if app == 0 {
            break;
        }
        let Some(size) = at.checked_add(4).and_then(|pos| u32_le(data, pos)) else {
            return Err(AppInfoError::Corrupt {
                reason: "truncated app entry header",
            });
        };
        let Some(entry_end) = at
            .checked_add(8)
            .and_then(|header_end| header_end.checked_add(size as usize))
        else {
            return Err(AppInfoError::Corrupt {
                reason: "truncated app entry",
            });
        };
        if size < 60 || entry_end > end {
            return Err(AppInfoError::Corrupt {
                reason: "truncated app entry",
            });
        }
        if wanted.contains(&app) {
            let Some(mut cursor) = at.checked_add(68) else {
                return Err(AppInfoError::Corrupt {
                    reason: "truncated app entry",
                });
            };
            let Some(root) = binary_object(data, &mut cursor, entry_end, keys.as_deref(), 0) else {
                return Err(AppInfoError::Corrupt {
                    reason: "malformed binary VDF entry",
                });
            };
            found.insert(app, unwrap_appinfo(root));
            if found.len() == wanted.len() {
                break;
            }
        }
        at = entry_end;
    }
    Ok(found)
}
/// Parse a standalone Valve binary KeyValues document (such as `shortcuts.vdf`).
/// Returns `None` on empty, truncated, or malformed input.
pub(super) fn parse_binary(data: &[u8]) -> Option<Vdf> {
    if data.is_empty() {
        return None;
    }
    let mut cursor = 0;
    let root = binary_object_with(data, &mut cursor, data.len(), None, 0, true)?;
    if !data[cursor..].iter().all(|&b| matches!(b, 0x08 | 0x0b)) {
        return None;
    }
    Some(root)
}

fn binary_object(
    data: &[u8],
    at: &mut usize,
    end: usize,
    keys: Option<&[&[u8]]>,
    depth: usize,
) -> Option<Vdf> {
    binary_object_with(data, at, end, keys, depth, false)
}

fn binary_object_with(
    data: &[u8],
    at: &mut usize,
    end: usize,
    keys: Option<&[&[u8]]>,
    depth: usize,
    allow_eof_root: bool,
) -> Option<Vdf> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut entries = vec![];
    let cstring = |at: &mut usize| -> Option<String> {
        let length = data.get(*at..end)?.iter().position(|b| *b == 0)?;
        let next = (*at).checked_add(length)?.checked_add(1)?;
        let text = String::from_utf8_lossy(&data[*at..*at + length]).into_owned();
        *at = next;
        Some(text)
    };
    let fixed = |at: &mut usize, size: usize| -> Option<u64> {
        let slice_end = (*at).checked_add(size)?;
        if slice_end > end {
            return None;
        }
        let bytes = data.get(*at..slice_end)?;
        *at = slice_end;
        Some(
            bytes
                .iter()
                .rev()
                .fold(0u64, |value, byte| value << 8 | u64::from(*byte)),
        )
    };
    while *at < end {
        let kind = data[*at];
        *at += 1;
        if matches!(kind, 0x08 | 0x0b) {
            return Some(Vdf::Object(entries));
        }
        let key = match keys {
            Some(keys) => String::from_utf8_lossy(keys.get(fixed(at, 4)? as usize)?).into_owned(),
            None => cstring(at)?,
        };
        let value = match kind {
            0x00 => binary_object_with(data, at, end, keys, depth + 1, false)?,
            0x01 => Vdf::Text(cstring(at)?),
            0x02..=0x04 | 0x06 => Vdf::Text(fixed(at, 4)?.to_string()),
            0x07 | 0x0a => Vdf::Text(fixed(at, 8)?.to_string()),
            0x05 => {
                let mut units = vec![];
                loop {
                    let unit = fixed(at, 2)? as u16;
                    if unit == 0 {
                        break;
                    }
                    units.push(unit);
                }
                Vdf::Text(String::from_utf16_lossy(&units))
            }
            _ => return None,
        };
        entries.push((key, value));
    }
    if allow_eof_root && depth == 0 && !entries.is_empty() {
        Some(Vdf::Object(entries))
    } else {
        None
    }
}
