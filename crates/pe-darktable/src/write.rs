//! Turning history entries into the XMP items darktable writes.

use crate::history::HistoryItem;
use crate::layout::encode_blob;
use crate::xmpdoc::{Array, ArrayKind, Item};

/// The `rdf:li` of one history entry, with its fields in darktable's order.
pub fn history_entry(item: &HistoryItem) -> Item {
    let field = |name: &str, value: String| (format!("darktable:{name}"), value);
    Item::Struct(vec![
        field("num", item.num.to_string()),
        field("operation", item.operation.clone()),
        field("enabled", u8::from(item.enabled).to_string()),
        field("modversion", item.version.to_string()),
        field("params", encode_blob(&item.params)),
        field("multi_name", item.multi_name.clone()),
        field(
            "multi_name_hand_edited",
            u8::from(item.multi_name_hand_edited).to_string(),
        ),
        field("multi_priority", item.multi_priority.to_string()),
        field("blendop_version", item.blend_version.to_string()),
        field("blendop_params", encode_blob(&item.blend_params)),
    ])
}

/// The `darktable:history` array of a list of entries.
pub fn history_array(items: &[HistoryItem]) -> Array {
    Array {
        kind: ArrayKind::Seq,
        items: items.iter().map(history_entry).collect(),
    }
}

/// darktable's `history_current_hash`: MD5 over the latest entry of each module instance up to the end
/// point (darktable counts entries with `num <= history_end`), in order, of those enabled: operation
/// name, parameters, blend parameters; then the module order version (4 bytes), and for a custom order
/// (version 0) the order list. `None` if no entry is enabled. As in darktable's
/// `_history_hash_compute_from_db`; matches all 47 known sidecars that carry the hash.
pub fn history_hash(
    items: &[HistoryItem],
    history_end: usize,
    iop_order_version: i32,
    iop_order_list: Option<&str>,
) -> Option<String> {
    use md5::{Digest, Md5};
    let mut latest: Vec<&HistoryItem> = Vec::new();
    for item in items.iter().filter(|i| i.num as usize <= history_end) {
        match latest
            .iter_mut()
            .find(|l| l.operation == item.operation && l.multi_priority == item.multi_priority)
        {
            Some(slot) if slot.num < item.num => *slot = item,
            Some(_) => {}
            None => latest.push(item),
        }
    }
    latest.sort_by_key(|i| i.num);
    let mut hasher = Md5::new();
    let mut any = false;
    for item in latest.into_iter().filter(|i| i.enabled) {
        hasher.update(item.operation.as_bytes());
        hasher.update(&item.params);
        hasher.update(&item.blend_params);
        any = true;
    }
    if !any {
        return None;
    }
    hasher.update(iop_order_version.to_le_bytes());
    if iop_order_version == 0
        && let Some(list) = iop_order_list
    {
        hasher.update(list.as_bytes());
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Appends entries to the history of a darktable sidecar document (normally darktable's own import
/// sidecar for the photo) and updates `history_end` and `history_current_hash` as darktable would.
///
/// Steps past the end point (undone edits) are dropped first, as darktable drops them when the
/// history grows again. Entries are numbered after the existing ones. A new instance of a module
/// (`multi_priority` above 0) is entered into `iop_order_list` right after the module's last
/// instance, as darktable writes it; the list is written, darktable's v50
/// order, if the sidecar had none. Refused: a module or blend version without a layout, a drawn mask
/// (it would need the mask history), and a new instance in a sidecar whose module order is not
/// darktable's v50 order for RAWs (version 4).
pub fn append_history(
    document: &mut crate::xmpdoc::Document,
    entries: &[HistoryItem],
) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    let sidecar = crate::xmp::Sidecar::parse(&document.to_xml())?;
    let mut history: Vec<HistoryItem> = sidecar.history[..sidecar.history_end].to_vec();
    for entry in entries {
        let label = entry.label();
        entry
            .decode()
            .with_context(|| format!("refusing to write {label}"))?;
        entry
            .decode_blend()
            .with_context(|| format!("refusing to write {label}"))?;
        ensure!(
            !entry.blending()?.drawn_mask,
            "refusing to write {label}: drawn masks are not supported"
        );
        let mut entry = entry.clone();
        entry.num = history.len() as u32;
        history.push(entry);
    }
    let version: i32 = document
        .property("darktable:iop_order_version")
        .context("the sidecar has no iop_order_version")?
        .parse()
        .context("bad iop_order_version")?;
    let list = with_instances(
        document.property("darktable:iop_order_list"),
        version,
        entries,
    )?;
    if let Some(list) = &list {
        document.set_property_after(
            "darktable:iop_order_list",
            list.clone(),
            "darktable:iop_order_version",
        );
    }
    let hash = history_hash(
        &history,
        history.len(),
        version,
        document.property("darktable:iop_order_list"),
    );
    document.set_array("darktable:history", history_array(&history));
    document.set_property("darktable:history_end", history.len().to_string());
    match hash {
        Some(hash) => document.set_property("darktable:history_current_hash", hash),
        None => document.remove_property("darktable:history_current_hash"),
    }
    Ok(())
}

/// darktable 5.6.2's module order v50 for RAWs (`iop_order_version` 4) as darktable writes it in
/// `iop_order_list`: every module's first instance. Taken from the owner's sidecars written by
/// darktable 5.6.2 (all 15 that carry a list agree once their added instances are left out).
pub const V50_ORDER: &str = "rawprepare,0,invert,0,temperature,0,rasterfile,0,highlights,0,cacorrect,0,hotpixels,0,rawdenoise,0,demosaic,0,denoiseprofile,0,bilateral,0,rotatepixels,0,scalepixels,0,lens,0,cacorrectrgb,0,hazeremoval,0,ashift,0,flip,0,enlargecanvas,0,overlay,0,clipping,0,liquify,0,spots,0,retouch,0,exposure,0,mask_manager,0,tonemap,0,toneequal,0,crop,0,graduatednd,0,profile_gamma,0,equalizer,0,colorin,0,channelmixerrgb,0,diffuse,0,censorize,0,negadoctor,0,blurs,0,primaries,0,nlmeans,0,colorchecker,0,defringe,0,atrous,0,lowpass,0,highpass,0,sharpen,0,colortransfer,0,colormapping,0,channelmixer,0,basicadj,0,colorharmonizer,0,colorbalance,0,colorequal,0,colorbalancergb,0,rgbcurve,0,rgblevels,0,basecurve,0,filmic,0,sigmoid,0,agx,0,filmicrgb,0,lut3d,0,colisa,0,tonecurve,0,levels,0,shadhi,0,zonesystem,0,globaltonemap,0,relight,0,bilat,0,colorcorrection,0,colorcontrast,0,velvia,0,vibrance,0,colorzones,0,bloom,0,colorize,0,lowlight,0,monochrome,0,grain,0,soften,0,splittoning,0,vignette,0,colorreconstruct,0,finalscale,0,colorout,0,clahe,0,overexposed,0,rawoverexposed,0,dither,0,borders,0,watermark,0,gamma,0";

/// The module order list with every new instance among `entries` added right after its module's
/// last instance; `None` when nothing needs to change (no new instance).
fn with_instances(
    list: Option<&str>,
    version: i32,
    entries: &[HistoryItem],
) -> anyhow::Result<Option<String>> {
    use anyhow::{bail, ensure};
    let new: Vec<&HistoryItem> = entries.iter().filter(|e| e.multi_priority > 0).collect();
    if new.is_empty() {
        return Ok(None);
    }
    ensure!(
        version == 4,
        "refusing to write {}: a new module instance needs darktable's v50 module order for RAWs \
         (iop_order_version 4), the sidecar has version {version}",
        new[0].label()
    );
    let text = list.unwrap_or(V50_ORDER);
    let items: Vec<&str> = text.split(',').collect();
    ensure!(items.len().is_multiple_of(2), "bad iop_order_list");
    let mut order: Vec<(String, i32)> = Vec::new();
    for pair in items.chunks(2) {
        let Ok(priority) = pair[1].parse() else {
            bail!("bad iop_order_list entry {},{}", pair[0], pair[1]);
        };
        order.push((pair[0].to_owned(), priority));
    }
    let mut changed = false;
    for entry in new {
        let (op, priority) = (entry.operation.as_str(), entry.multi_priority);
        if order.iter().any(|(o, p)| o == op && *p == priority) {
            continue;
        }
        let Some(last) = order.iter().rposition(|(o, _)| o == op) else {
            bail!(
                "refusing to write {}: {op} is not in the module order",
                entry.label()
            );
        };
        order.insert(last + 1, (op.to_owned(), priority));
        changed = true;
    }
    Ok(changed.then(|| {
        order
            .iter()
            .map(|(o, p)| format!("{o},{p}"))
            .collect::<Vec<_>>()
            .join(",")
    }))
}

/// The sidecar with the given modules turned off by one more history entry each (first instances
/// that are on); returns the text and the modules turned off. Used to render a reference without
/// its geometry, so it lines up with renders that have none.
pub fn disable_modules(
    sidecar: &str,
    operations: &[&str],
) -> anyhow::Result<(String, Vec<String>)> {
    let parsed = crate::xmp::Sidecar::parse(sidecar)?;
    let off: Vec<HistoryItem> = parsed
        .modules()
        .into_iter()
        .filter(|m| {
            m.enabled && m.multi_priority == 0 && operations.contains(&m.operation.as_str())
        })
        .map(|m| HistoryItem {
            enabled: false,
            ..m
        })
        .collect();
    if off.is_empty() {
        return Ok((sidecar.to_owned(), vec![]));
    }
    let names = off.iter().map(|m| m.operation.clone()).collect();
    let mut document = crate::xmpdoc::Document::parse(sidecar)?;
    append_history(&mut document, &off)?;
    Ok((document.to_xml(), names))
}
