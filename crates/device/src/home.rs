//! The home screen's layout, from SpringBoard's icon state.

use phone::Place;
use plist::Value;

/// An app, a web clip, or a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Icon {
    pub name: String,
    pub bundle_id: Option<String>,
    /// What is inside, over all of its pages. Empty unless this is a folder.
    pub folder: Vec<Icon>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HomeScreen {
    pub dock: Vec<Icon>,
    /// Left to right. Widgets are left out.
    pub pages: Vec<Vec<Icon>>,
}

pub(crate) fn layout(v: &Value) -> Option<HomeScreen> {
    let mut pages = v.as_array()?.iter().map(|p| icons(p, 0));
    Some(HomeScreen { dock: pages.next()?, pages: pages.collect() })
}

pub(crate) fn places(h: &HomeScreen) -> Vec<(String, Place)> {
    let mut v = Vec::new();
    let pages = std::iter::once((None, &h.dock)).chain(h.pages.iter().enumerate().map(|(i, p)| (Some(i as u32 + 1), p)));
    for (page, icons) in pages {
        for i in icons {
            if let Some(id) = &i.bundle_id {
                v.push((id.clone(), page.map_or(Place::Dock, Place::Page)));
            }
            v.extend(i.folder.iter().filter_map(|a| Some((a.bundle_id.clone()?, Place::Folder(page, i.name.clone())))));
        }
    }
    v
}

fn icons(list: &Value, depth: u8) -> Vec<Icon> {
    list.as_array().into_iter().flatten().filter_map(|i| icon(i, depth)).collect()
}

fn icon(v: &Value, depth: u8) -> Option<Icon> {
    let d = v.as_dictionary()?;
    let text = |k: &str| d.get(k).and_then(Value::as_string).map(str::to_owned);
    let name = text("displayName");
    if let Some(lists) = d.get("iconLists").and_then(Value::as_array).filter(|_| depth < 4) {
        return Some(Icon { name: name.unwrap_or_default(), bundle_id: None, folder: lists.iter().flat_map(|l| icons(l, depth + 1)).collect() });
    }
    let bundle_id = text("bundleIdentifier").or_else(|| text("displayIdentifier"));
    Some(Icon { name: name.or_else(|| bundle_id.clone())?, bundle_id, folder: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use plist::Dictionary;

    fn dict(kv: &[(&str, Value)]) -> Value {
        Value::Dictionary(kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<Dictionary>())
    }

    #[test]
    fn dock_folders_and_odd_entries() {
        let app = |n: &str| dict(&[("displayName", n.into()), ("bundleIdentifier", format!("com.x.{n}").into())]);
        let folder = dict(&[("displayName", "F".into()), ("iconLists", Value::Array(vec![Value::Array(vec![app("a")]), Value::Array(vec![app("b")])]))]);
        let widget = dict(&[("elementType", "widget".into())]);
        let v = Value::Array(vec![Value::Array(vec![app("dock")]), Value::Array(vec![folder, widget, Value::Boolean(true), app("c")]), "junk".into()]);
        let h = layout(&v).unwrap();
        assert_eq!(h.dock[0].bundle_id.as_deref(), Some("com.x.dock"));
        assert_eq!((h.pages.len(), h.pages[0].len(), h.pages[0][0].folder.len()), (2, 2, 2));
        let at = |id: &str| places(&h).into_iter().find(|p| p.0 == id).map(|p| p.1);
        assert_eq!((at("com.x.dock"), at("com.x.c"), at("com.x.b")), (Some(Place::Dock), Some(Place::Page(1)), Some(Place::Folder(Some(1), "F".into()))));
        assert_eq!(at("com.x.none"), None);
        assert!(layout(&Value::Boolean(false)).is_none() && layout(&Value::Array(vec![])).is_none());
    }
}
