//! Label order: how a tab's processes are ordered wherever the user has not
//! arranged them. Pure.

use std::collections::BTreeMap;

use wire::Path;

/// Processes in label order: siblings by label, each before the processes
/// below it. Built only by [`Ordered::by_label`], so the layout rule never
/// meets processes in another order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ordered(Vec<Path>);

/// One step of a path's place: its label lowercased, its label, then its
/// segment, so that no two paths tie.
type Step = (String, String, String);

impl Ordered {
    /// The `labelled` paths in label order, each once, with the label first
    /// given for it. Along each path, the label of each node is the one given
    /// for it, or else its segment; labels compare lowercased, then exactly.
    pub fn by_label<L: AsRef<str>>(labelled: impl IntoIterator<Item = (Path, L)>) -> Ordered {
        let mut labels: BTreeMap<Path, String> = BTreeMap::new();
        for (path, label) in labelled {
            labels
                .entry(path)
                .or_insert_with(|| label.as_ref().to_string());
        }
        let place = |path: &Path| -> Vec<Step> {
            let mut prefix = Path::root();
            path.segments()
                .iter()
                .map(|segment| {
                    prefix = prefix.child(segment.clone());
                    let label = labels.get(&prefix).map_or(segment.as_str(), String::as_str);
                    (
                        label.to_lowercase(),
                        label.to_string(),
                        segment.as_str().to_string(),
                    )
                })
                .collect()
        };
        let mut placed: Vec<(Vec<Step>, Path)> = labels
            .keys()
            .map(|path| (place(path), path.clone()))
            .collect();
        placed.sort();
        Ordered(placed.into_iter().map(|(_, path)| path).collect())
    }

    /// The paths, in label order.
    pub fn paths(&self) -> &[Path] {
        &self.0
    }
}
