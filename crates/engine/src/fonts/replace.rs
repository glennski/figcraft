//! `font.replace` (RSB-113): swap one font family for another in the document's text, the way a
//! replace dialog does. The command is the whole feature: the Missing fonts window, a CLI script
//! and an MCP agent all call it, so a file with a font this machine lacks can be settled without a
//! window. It edits the document (it is undoable), so a saved or exported file carries the
//! replacement; the stand-in a missing family is drawn and measured in until then is the fallback
//! font (`reissbrett_text`), and [`missing_hint`] says so in a result.

use std::collections::BTreeSet;

use reissbrett_doc::{Document, NodeId, NodeKind, StyleKind, VariableType, VariableValue};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::fonts::{Missing, missing, refit};
use crate::params::{get, req_string, req_targets};
use crate::{Result, Session, bad, spec};

/// What [`replace`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Replaced {
    /// Text layers whose own font or styled ranges changed.
    pub layers: Vec<NodeId>,
    /// Text styles that named the family.
    pub styles: usize,
    /// Values of string variables bound to a font family that named it.
    pub variables: usize,
    /// Auto-sizing layers whose box was measured again in the replacement.
    pub resized: Vec<NodeId>,
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Use `with` wherever the text of `doc` names `family` (any case): the font of the layers under
/// `under` (every layer: `None`), their styled ranges and, for the whole document, the text styles
/// and the font family variables. Auto-sizing layers are measured again.
pub fn replace(doc: &mut Document, family: &str, with: &str, under: Option<&[NodeId]>) -> Replaced {
    let scope: Option<BTreeSet<NodeId>> = under.map(|ids| ids.iter().flat_map(|i| doc.subtree(*i)).collect());
    let ids: Vec<NodeId> =
        doc.nodes().filter(|n| matches!(n.kind, NodeKind::Text(_)) && scope.as_ref().is_none_or(|s| s.contains(&n.id))).map(|n| n.id).collect();
    let mut out = Replaced::default();
    let before = doc.clone();
    for id in ids {
        let Some(NodeKind::Text(t)) = doc.get_mut(id).ok().map(|n| &mut n.kind) else { continue };
        let mut changed = false;
        if same(&t.style.font_family, family) {
            t.style.font_family = with.to_string();
            changed = true;
        }
        for run in t.runs.iter_mut().filter(|r| same(&r.style.font_family, family)) {
            run.style.font_family = with.to_string();
            changed = true;
        }
        if changed {
            out.layers.push(id);
        }
    }
    if scope.is_none() {
        for st in &mut doc.styles {
            if let StyleKind::Text { style, .. } = &mut st.kind
                && same(&style.font_family, family)
            {
                style.font_family = with.to_string();
                out.styles += 1;
            }
        }
        let bound: BTreeSet<String> = doc
            .nodes()
            .filter_map(|n| n.bound.get("fontFamily"))
            .chain(doc.styles.iter().filter_map(|s| s.bound.get("fontFamily")))
            .cloned()
            .collect();
        for var in doc.variables.variables.iter_mut().filter(|v| v.kind == VariableType::String && bound.contains(&v.id)) {
            for value in var.values.values_mut() {
                if let VariableValue::String(s) = value
                    && same(s, family)
                {
                    *s = with.to_string();
                    out.variables += 1;
                }
            }
        }
    }
    if !out.layers.is_empty() {
        doc.mark_dirty(out.layers.iter().copied());
        crate::normalize(doc, &before);
        out.resized = refit(doc, Some(&out.layers), None);
    }
    out
}

/// A sentence for a result: these families aren't installed, so the text is drawn and measured in
/// a stand-in font. `None` when nothing is missing.
pub fn missing_hint(missing: &[Missing]) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let names: Vec<String> = missing.iter().map(|m| format!("\"{}\"", m.family)).collect();
    Some(format!(
        "fonts not installed here: {}. Their text is laid out and drawn in a stand-in font, so sizes and exports differ from the real fonts. Settle it with font.replace {{family, with}}, or with a connection and downloads turned on font.download {{family}}",
        names.join(", ")
    ))
}

/// The `missingFonts` and `fontWarning` entries of a result for `doc`, once the installed fonts are
/// indexed (before that every family would look missing). Empty when nothing is missing.
pub fn missing_note(doc: &Document) -> Option<(Vec<Value>, String)> {
    // A headless process indexes the installed fonts when the database is first asked: ask, so a
    // run that laid out no text yet doesn't see every family as missing.
    let _ = reissbrett_text::has_family("");
    if !reissbrett_text::installed_fonts_known() {
        return None;
    }
    let list = missing(doc);
    let hint = missing_hint(&list)?;
    Some((list.iter().map(|m| json!({"family": m.family, "layers": m.layers, "source": m.source})).collect(), hint))
}

fn font_replace(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "font.replace";
    let family = req_string(CMD, p, "family")?.trim().to_string();
    let with = req_string(CMD, p, "with")?.trim().to_string();
    if family.is_empty() || with.is_empty() {
        return Err(bad(CMD, "`family` and `with` are family names"));
    }
    if same(&family, &with) {
        return Err(bad(CMD, "`with` is the family itself: name another family"));
    }
    // The replacement is drawn from now on, so it has to be a font this machine has.
    if !reissbrett_text::has_family(&with) {
        return Err(bad(CMD, format!("{with} is not installed: replace with an installed family (font.installed lists them)")));
    }
    let under = match get(p, "ids") {
        None | Some(Value::Null) => None,
        Some(_) => Some(req_targets(CMD, s, p)?),
    };
    let r = replace(s.doc_mut()?, &family, &with, under.as_deref());
    let still = s.doc().map(missing).unwrap_or_default();
    Ok(json!({
        "family": family,
        "with": with,
        "layers": r.layers,
        "styles": r.styles,
        "variables": r.variables,
        "resized": r.resized,
        "missing": still.iter().map(|m| json!({"family": m.family, "layers": m.layers, "source": m.source})).collect::<Vec<_>>(),
    }))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![spec!(
        "font.replace",
        "Replace font",
        "{family, with, ids? (only these layers and the text in them; default: the whole document, which also takes its text styles and font family variables)}  uses the installed family `with` wherever the text names `family` (any case), e.g. for a font this machine lacks, and measures auto-sizing text again. Undoable; a script of a CLI run or an agent sends it before its other steps (`reissbrett-cli run`, MCP). Also settles a family that stays downloadable later: font.download still fetches it → {family, with, layers: [ids], styles, variables, resized: [ids], missing: [{family, layers, source}] (what the document still names that isn't installed)}",
        true,
        font_replace
    )]
}
