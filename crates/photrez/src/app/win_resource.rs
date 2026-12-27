const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const CODEPAGE_UNICODE: u16 = 0x04B0;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoffArch {
    X86,
    X86_64,
    Aarch64,
}

#[allow(dead_code)]
impl CoffArch {
    fn machine(self) -> u16 {
        match self {
            Self::X86 => 0x014C,
            Self::X86_64 => 0x8664,
            Self::Aarch64 => 0xAA64,
        }
    }

    fn rva_reloc_type(self) -> u16 {
        match self {
            Self::X86 => 0x0007,
            Self::X86_64 => 0x0003,
            Self::Aarch64 => 0x0002,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IconEntry<'a> {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) color_count: u8,
    pub(crate) planes: u16,
    pub(crate) bit_count: u16,
    pub(crate) data: &'a [u8],
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VersionMetadata<'a> {
    pub(crate) package_version: &'a str,
    pub(crate) product_name: &'a str,
    pub(crate) file_description: &'a str,
    pub(crate) original_filename: &'a str,
    pub(crate) internal_name: &'a str,
    pub(crate) legal_copyright: &'a str,
}

#[allow(dead_code)]
pub(crate) fn parse_ico(bytes: &[u8]) -> Result<Vec<IconEntry<'_>>, &'static str> {
    if bytes.len() < 6 {
        return Err("icon header truncated");
    }
    let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
    let resource_type = u16::from_le_bytes([bytes[2], bytes[3]]);
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if reserved != 0 || resource_type != 1 || count == 0 {
        return Err("invalid ICO header");
    }
    let table_end = 6usize
        .checked_add(count.checked_mul(16).ok_or("icon directory overflow")?)
        .ok_or("icon directory overflow")?;
    if bytes.len() < table_end {
        return Err("icon directory truncated");
    }
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let base = 6 + index * 16;
        let width = if bytes[base] == 0 {
            256
        } else {
            u32::from(bytes[base])
        };
        let height = if bytes[base + 1] == 0 {
            256
        } else {
            u32::from(bytes[base + 1])
        };
        let color_count = bytes[base + 2];
        let planes = u16::from_le_bytes([bytes[base + 4], bytes[base + 5]]);
        let bit_count = u16::from_le_bytes([bytes[base + 6], bytes[base + 7]]);
        let size = u32::from_le_bytes([
            bytes[base + 8],
            bytes[base + 9],
            bytes[base + 10],
            bytes[base + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            bytes[base + 12],
            bytes[base + 13],
            bytes[base + 14],
            bytes[base + 15],
        ]) as usize;
        let end = offset
            .checked_add(size)
            .ok_or("icon entry range overflow")?;
        if size == 0 || end > bytes.len() {
            return Err("icon image payload out of bounds");
        }
        entries.push(IconEntry {
            width,
            height,
            color_count,
            planes,
            bit_count,
            data: &bytes[offset..end],
        });
    }
    Ok(entries)
}

#[allow(dead_code)]
pub(crate) fn select_icon_entry<'a>(
    entries: &'a [IconEntry<'a>],
    target_px: u32,
) -> Option<&'a IconEntry<'a>> {
    if entries.is_empty() {
        return None;
    }
    let exact = entries
        .iter()
        .filter(|entry| entry.width == target_px && entry.height == target_px)
        .max_by_key(|entry| entry.bit_count);
    if exact.is_some() {
        return exact;
    }
    let larger = entries
        .iter()
        .filter(|entry| entry.width >= target_px && entry.height >= target_px)
        .min_by(|left, right| {
            let left_dim = left.width.max(left.height);
            let right_dim = right.width.max(right.height);
            left_dim
                .cmp(&right_dim)
                .then_with(|| right.bit_count.cmp(&left.bit_count))
        });
    if larger.is_some() {
        return larger;
    }
    entries
        .iter()
        .max_by_key(|entry| (entry.width.max(entry.height), entry.bit_count))
}

#[allow(dead_code)]
pub(crate) fn parse_semver(version: &str) -> (u16, u16, u16, u16) {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let mut parts = core
        .split('.')
        .map(|segment| segment.parse::<u16>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

#[allow(dead_code)]
fn align4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

#[allow(dead_code)]
fn push_utf16_nul(buf: &mut Vec<u8>, text: &str) {
    for unit in text.encode_utf16() {
        buf.extend_from_slice(&unit.to_le_bytes());
    }
    buf.extend_from_slice(&0u16.to_le_bytes());
}

#[allow(dead_code)]
fn build_version_block(
    key: &str,
    value_type: u16,
    value_len: u16,
    value_bytes: &[u8],
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut block = Vec::new();
    block.extend_from_slice(&0u16.to_le_bytes());
    block.extend_from_slice(&value_len.to_le_bytes());
    block.extend_from_slice(&value_type.to_le_bytes());
    push_utf16_nul(&mut block, key);
    if !value_bytes.is_empty() || !children.is_empty() {
        align4(&mut block);
    }
    block.extend_from_slice(value_bytes);
    for child in children {
        align4(&mut block);
        block.extend_from_slice(child);
    }
    let total_len = u16::try_from(block.len()).unwrap_or(u16::MAX);
    block[0..2].copy_from_slice(&total_len.to_le_bytes());
    block
}

#[allow(dead_code)]
fn build_version_string(key: &str, value: &str) -> Vec<u8> {
    let mut value_bytes = Vec::with_capacity((value.len() + 1) * 2);
    push_utf16_nul(&mut value_bytes, value);
    let value_utf16_units = u16::try_from(value_bytes.len() / 2).unwrap_or(u16::MAX);
    build_version_block(key, 1, value_utf16_units, &value_bytes, &[])
}

#[allow(dead_code)]
pub(crate) fn build_version_info(meta: &VersionMetadata<'_>) -> Vec<u8> {
    let (major, minor, patch, build) = parse_semver(meta.package_version);
    let file_version_str = format!("{major}.{minor}.{patch}.{build}");
    let version_ms = (u32::from(major) << 16) | u32::from(minor);
    let version_ls = (u32::from(patch) << 16) | u32::from(build);

    let mut fixed = Vec::with_capacity(52);
    for word in [
        0xFEEF_04BDu32,
        0x0001_0000,
        version_ms,
        version_ls,
        version_ms,
        version_ls,
        0x0000_003F,
        0,
        0x0004_0004,
        0x0000_0001,
        0,
        0,
        0,
    ] {
        fixed.extend_from_slice(&word.to_le_bytes());
    }

    let string_entries = [
        ("FileDescription", meta.file_description),
        ("FileVersion", file_version_str.as_str()),
        ("InternalName", meta.internal_name),
        ("LegalCopyright", meta.legal_copyright),
        ("OriginalFilename", meta.original_filename),
        ("ProductName", meta.product_name),
        ("ProductVersion", meta.package_version),
    ];
    let string_children: Vec<Vec<u8>> = string_entries
        .iter()
        .map(|(key, value)| build_version_string(key, value))
        .collect();
    let string_table = build_version_block("040904B0", 1, 0, &[], &string_children);
    let string_file_info = build_version_block("StringFileInfo", 1, 0, &[], &[string_table]);

    let mut translation_bytes = Vec::with_capacity(4);
    translation_bytes.extend_from_slice(&LANG_EN_US.to_le_bytes());
    translation_bytes.extend_from_slice(&CODEPAGE_UNICODE.to_le_bytes());
    let var_translation = build_version_block("Translation", 0, 4, &translation_bytes, &[]);
    let var_file_info = build_version_block("VarFileInfo", 1, 0, &[], &[var_translation]);

    build_version_block(
        "VS_VERSION_INFO",
        0,
        52,
        &fixed,
        &[string_file_info, var_file_info],
    )
}

#[allow(dead_code)]
fn build_group_icon_data(entries: &[IconEntry<'_>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + entries.len() * 14);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (index, entry) in entries.iter().enumerate() {
        let width = if entry.width >= 256 {
            0
        } else {
            entry.width as u8
        };
        let height = if entry.height >= 256 {
            0
        } else {
            entry.height as u8
        };
        out.push(width);
        out.push(height);
        out.push(entry.color_count);
        out.push(0);
        out.extend_from_slice(&entry.planes.to_le_bytes());
        out.extend_from_slice(&entry.bit_count.to_le_bytes());
        out.extend_from_slice(&(entry.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&((index + 1) as u16).to_le_bytes());
    }
    out
}

#[allow(dead_code)]
fn push_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, lang: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0x0030u16.to_le_bytes());
    out.extend_from_slice(&lang.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    align4(out);
}

#[allow(dead_code)]
pub(crate) fn build_res_file(
    entries: &[IconEntry<'_>],
    version_info: Option<&[u8]>,
    manifest_xml: Option<&[u8]>,
) -> Vec<u8> {
    let group_icon = build_group_icon_data(entries);
    let mut out = Vec::new();
    // 32-byte Win32 .res sentinel header required before the first resource entry.
    for word in [0u32, 32, 0x0000_FFFF, 0x0000_FFFF, 0, 0, 0, 0] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for (index, entry) in entries.iter().enumerate() {
        push_res_entry(
            &mut out,
            RT_ICON,
            (index + 1) as u16,
            LANG_EN_US,
            entry.data,
        );
    }
    push_res_entry(&mut out, RT_GROUP_ICON, 1, LANG_EN_US, &group_icon);
    if let Some(version_bytes) = version_info {
        push_res_entry(&mut out, RT_VERSION, 1, LANG_EN_US, version_bytes);
    }
    if let Some(manifest_bytes) = manifest_xml {
        push_res_entry(&mut out, RT_MANIFEST, 1, LANG_EN_US, manifest_bytes);
    }
    out
}

#[allow(dead_code)]
fn push_rsrc_dir_header(buf: &mut Vec<u8>, id_entries: u16) {
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&id_entries.to_le_bytes());
}

#[allow(dead_code)]
struct ResourceGroup<'a> {
    type_id: u32,
    items: Vec<(u32, &'a [u8])>,
}

#[allow(dead_code)]
pub(crate) fn build_coff_rsrc_object(
    entries: &[IconEntry<'_>],
    version_info: Option<&[u8]>,
    arch: CoffArch,
) -> Vec<u8> {
    let group_icon = build_group_icon_data(entries);
    let mut groups: Vec<ResourceGroup<'_>> = Vec::with_capacity(3);
    groups.push(ResourceGroup {
        type_id: u32::from(RT_ICON),
        items: entries
            .iter()
            .enumerate()
            .map(|(index, entry)| ((index + 1) as u32, entry.data))
            .collect(),
    });
    groups.push(ResourceGroup {
        type_id: u32::from(RT_GROUP_ICON),
        items: vec![(1, group_icon.as_slice())],
    });
    if let Some(version_bytes) = version_info {
        groups.push(ResourceGroup {
            type_id: u32::from(RT_VERSION),
            items: vec![(1, version_bytes)],
        });
    }
    // COFF .rsrc directory entries must be sorted by numeric ID ascending.
    groups.sort_by_key(|group| group.type_id);

    let total_items: usize = groups.iter().map(|group| group.items.len()).sum();
    let level1_size = 16 + groups.len() * 8;
    let mut level2_offsets = Vec::with_capacity(groups.len());
    let mut level3_start = level1_size;
    for group in &groups {
        level2_offsets.push(level3_start);
        level3_start += 16 + group.items.len() * 8;
    }
    let data_entries_start = level3_start + total_items * 24;
    let blobs_start = data_entries_start + total_items * 16;

    let mut rsrc = Vec::with_capacity(blobs_start);
    push_rsrc_dir_header(&mut rsrc, groups.len() as u16);
    for (group_index, group) in groups.iter().enumerate() {
        rsrc.extend_from_slice(&group.type_id.to_le_bytes());
        rsrc.extend_from_slice(
            &(0x8000_0000u32 | level2_offsets[group_index] as u32).to_le_bytes(),
        );
    }

    let mut flat_index = 0usize;
    for group in &groups {
        push_rsrc_dir_header(&mut rsrc, group.items.len() as u16);
        for (res_id, _) in &group.items {
            let level3_offset = level3_start + flat_index * 24;
            rsrc.extend_from_slice(&res_id.to_le_bytes());
            rsrc.extend_from_slice(&(0x8000_0000u32 | level3_offset as u32).to_le_bytes());
            flat_index += 1;
        }
    }

    for index in 0..total_items {
        push_rsrc_dir_header(&mut rsrc, 1);
        let data_entry_offset = data_entries_start + index * 16;
        rsrc.extend_from_slice(&u32::from(LANG_EN_US).to_le_bytes());
        rsrc.extend_from_slice(&(data_entry_offset as u32).to_le_bytes());
    }

    let mut blob_offsets = Vec::with_capacity(total_items);
    let mut blob_cursor = blobs_start;
    for group in &groups {
        for (_, data) in &group.items {
            blob_offsets.push((blob_cursor, data.len()));
            blob_cursor += data.len();
            blob_cursor = (blob_cursor + 3) & !3;
        }
    }

    let mut reloc_offsets = Vec::with_capacity(total_items);
    for (blob_offset, blob_len) in &blob_offsets {
        reloc_offsets.push(rsrc.len() as u32);
        rsrc.extend_from_slice(&(*blob_offset as u32).to_le_bytes());
        rsrc.extend_from_slice(&(*blob_len as u32).to_le_bytes());
        rsrc.extend_from_slice(&0u32.to_le_bytes());
        rsrc.extend_from_slice(&0u32.to_le_bytes());
    }

    for group in &groups {
        for (_, data) in &group.items {
            rsrc.extend_from_slice(data);
            align4(&mut rsrc);
        }
    }

    let raw_data_ptr = 20u32 + 40u32;
    let relocs_ptr = raw_data_ptr + rsrc.len() as u32;
    let symtab_ptr = relocs_ptr + (reloc_offsets.len() * 10) as u32;

    let mut obj = Vec::with_capacity(symtab_ptr as usize + 22);
    obj.extend_from_slice(&arch.machine().to_le_bytes());
    obj.extend_from_slice(&1u16.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&symtab_ptr.to_le_bytes());
    obj.extend_from_slice(&1u32.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());

    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&(rsrc.len() as u32).to_le_bytes());
    obj.extend_from_slice(&raw_data_ptr.to_le_bytes());
    obj.extend_from_slice(&relocs_ptr.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&(reloc_offsets.len() as u16).to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    obj.extend_from_slice(&0x4000_0040u32.to_le_bytes());

    obj.extend_from_slice(&rsrc);

    let reloc_type = arch.rva_reloc_type();
    for virtual_address in reloc_offsets {
        obj.extend_from_slice(&virtual_address.to_le_bytes());
        obj.extend_from_slice(&0u32.to_le_bytes());
        obj.extend_from_slice(&reloc_type.to_le_bytes());
    }

    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&1i16.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    obj.push(3);
    obj.push(0);

    obj.extend_from_slice(&4u32.to_le_bytes());
    obj
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICON_ICO: &[u8] = include_bytes!("../../assets/icons/icon.ico");

    fn utf16_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn contains_slice(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn embedded_icon_ico_has_expected_multi_dpi_entries() {
        let entries = parse_ico(ICON_ICO).expect("icon.ico must parse cleanly");
        let widths: Vec<u32> = entries.iter().map(|entry| entry.width).collect();
        assert_eq!(widths, vec![16, 24, 32, 48, 64, 128, 256]);
        for entry in &entries {
            assert_eq!(entry.width, entry.height);
            assert_eq!(entry.bit_count, 32);
            assert!(!entry.data.is_empty());
        }
    }

    #[test]
    fn select_icon_entry_picks_best_match_for_standard_sizes() {
        let entries = parse_ico(ICON_ICO).expect("icon.ico must parse cleanly");
        assert_eq!(select_icon_entry(&entries, 16).map(|e| e.width), Some(16));
        assert_eq!(select_icon_entry(&entries, 32).map(|e| e.width), Some(32));
        assert_eq!(select_icon_entry(&entries, 48).map(|e| e.width), Some(48));
        assert_eq!(select_icon_entry(&entries, 256).map(|e| e.width), Some(256));
        assert_eq!(select_icon_entry(&entries, 20).map(|e| e.width), Some(24));
        assert_eq!(select_icon_entry(&entries, 512).map(|e| e.width), Some(256));
    }

    #[test]
    fn parse_semver_handles_standard_and_prerelease_versions() {
        assert_eq!(parse_semver("0.2.0"), (0, 2, 0, 0));
        assert_eq!(parse_semver("1.4.9-rc.2+meta"), (1, 4, 9, 0));
    }

    #[test]
    fn build_version_info_encodes_fixed_info_and_string_table() {
        let meta = VersionMetadata {
            package_version: "0.2.0",
            product_name: "Photrez",
            file_description: "Photrez - Native Desktop Image Editor",
            original_filename: "photrez.exe",
            internal_name: "photrez",
            legal_copyright: "Copyright (c) Photrez contributors (AGPL-3.0-or-later)",
        };
        let bytes = build_version_info(&meta);
        assert!(bytes.len() > 128);
        assert_eq!(
            u16::from_le_bytes([bytes[0], bytes[1]]) as usize,
            bytes.len()
        );
        assert!(contains_slice(&bytes, &0xFEEF_04BDu32.to_le_bytes()));
        for expected in [
            "VS_VERSION_INFO",
            "StringFileInfo",
            "040904B0",
            "ProductName",
            "Photrez",
            "FileDescription",
            "Photrez - Native Desktop Image Editor",
            "OriginalFilename",
            "photrez.exe",
            "InternalName",
            "photrez",
            "FileVersion",
            "0.2.0.0",
            "ProductVersion",
            "0.2.0",
            "VarFileInfo",
            "Translation",
        ] {
            assert!(
                contains_slice(&bytes, &utf16_bytes(expected)),
                "missing UTF-16LE string {expected}"
            );
        }
    }

    #[test]
    fn build_res_file_contains_icon_group_and_version_resources() {
        let entries = parse_ico(ICON_ICO).expect("icon.ico must parse cleanly");
        let meta = VersionMetadata {
            package_version: "0.2.0",
            product_name: "Photrez",
            file_description: "Photrez - Native Desktop Image Editor",
            original_filename: "photrez.exe",
            internal_name: "photrez",
            legal_copyright: "Copyright (c) Photrez contributors (AGPL-3.0-or-later)",
        };
        let version_info = build_version_info(&meta);
        let res = build_res_file(&entries, Some(&version_info), Some(b"<assembly/>"));
        assert!(res.len() > ICON_ICO.len());
        assert_eq!(u32::from_le_bytes([res[0], res[1], res[2], res[3]]), 0);
        assert_eq!(u32::from_le_bytes([res[4], res[5], res[6], res[7]]), 32);

        let mut cursor = 32usize;
        let mut resource_types = Vec::new();
        while cursor + 32 <= res.len() {
            let data_size =
                u32::from_le_bytes(res[cursor..cursor + 4].try_into().unwrap()) as usize;
            let header_size =
                u32::from_le_bytes(res[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
            let type_id = u16::from_le_bytes([res[cursor + 10], res[cursor + 11]]);
            resource_types.push(type_id);
            cursor += header_size + data_size;
            cursor = (cursor + 3) & !3;
        }
        assert_eq!(cursor, res.len());
        assert_eq!(
            resource_types.iter().filter(|&&t| t == 3).count(),
            entries.len()
        );
        assert_eq!(resource_types.iter().filter(|&&t| t == 14).count(), 1);
        assert_eq!(resource_types.iter().filter(|&&t| t == 16).count(), 1);
        assert_eq!(resource_types.iter().filter(|&&t| t == 24).count(), 1);
    }

    #[test]
    fn build_coff_rsrc_object_encodes_valid_coff_header_and_relocations() {
        let entries = parse_ico(ICON_ICO).expect("icon.ico must parse cleanly");
        let meta = VersionMetadata {
            package_version: "0.2.0",
            product_name: "Photrez",
            file_description: "Photrez - Native Desktop Image Editor",
            original_filename: "photrez.exe",
            internal_name: "photrez",
            legal_copyright: "Copyright (c) Photrez contributors (AGPL-3.0-or-later)",
        };
        let version_info = build_version_info(&meta);
        let obj = build_coff_rsrc_object(&entries, Some(&version_info), CoffArch::X86_64);
        assert!(obj.len() > 60);
        assert_eq!(u16::from_le_bytes([obj[0], obj[1]]), 0x8664);
        assert_eq!(u16::from_le_bytes([obj[2], obj[3]]), 1);
        assert_eq!(&obj[20..28], b".rsrc\0\0\0");
        let num_relocs = u16::from_le_bytes([obj[52], obj[53]]) as usize;
        assert_eq!(num_relocs, entries.len() + 2);
        let raw_ptr = u32::from_le_bytes(obj[40..44].try_into().unwrap()) as usize;
        let type_count = u16::from_le_bytes([obj[raw_ptr + 14], obj[raw_ptr + 15]]);
        assert_eq!(type_count, 3);
        let first_type = u32::from_le_bytes(obj[raw_ptr + 16..raw_ptr + 20].try_into().unwrap());
        let second_type = u32::from_le_bytes(obj[raw_ptr + 24..raw_ptr + 28].try_into().unwrap());
        let third_type = u32::from_le_bytes(obj[raw_ptr + 32..raw_ptr + 36].try_into().unwrap());
        assert_eq!((first_type, second_type, third_type), (3, 14, 16));
    }
}
