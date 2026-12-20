//! Keep Slint's delegates (and their focus, gestures and animation state)
//! attached to the same items across engine and LAN refreshes.
use slint::{Model, ModelRc, VecModel};

mod viewport;
pub use viewport::window;

pub fn update<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    next: Vec<T>,
    same_item: impl Fn(&T, &T) -> bool,
    install: impl FnOnce(ModelRc<T>),
) {
    if let Some(rows) = current.as_any().downcast_ref::<VecModel<T>>() {
        reconcile(rows, next, same_item);
    } else if !next.is_empty() || current.row_count() != 0 {
        install(ModelRc::new(VecModel::from(next)));
    }
}

pub fn reconcile<T: Clone + PartialEq + 'static>(
    rows: &VecModel<T>,
    next: Vec<T>,
    same_item: impl Fn(&T, &T) -> bool,
) {
    // Preserve both sides of an insertion/removal. A new order (e.g. a
    // different Ready sort) must not reuse a delegate for a different ID.
    let old_len = rows.row_count();
    let new_len = next.len();
    let start = rows
        .iter()
        .zip(&next)
        .take_while(|(a, b)| same_item(a, b))
        .count();
    let tail = old_len.min(new_len) - start;
    let reordered = tail > 0
        && (old_len == new_len
            || rows
                .iter()
                .skip(old_len - tail)
                .zip(&next[new_len - tail..])
                .any(|(a, b)| !same_item(&a, b)));
    if reordered || old_len.abs_diff(new_len) > 1 {
        // A single reset is cheaper than shifting a large filtered list repeatedly.
        rows.set_vec(next);
        return;
    }
    if old_len < new_len {
        rows.insert(start, next[start].clone());
    } else if old_len > new_len {
        rows.remove(start);
    }
    for (index, row) in next.into_iter().enumerate() {
        if rows.row_data(index).as_ref() != Some(&row) {
            rows.set_row_data(index, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_keep_the_model_and_match_values_by_identity() {
        let rows = ModelRc::new(VecModel::from(vec![("a", 1), ("c", 2)]));
        for expected in [
            vec![("a", 1), ("b", 2), ("c", 3)],
            vec![("b", 3), ("c", 4)],
            vec![("c", 4), ("b", 3)],
            vec![("c", 4), ("b", 3)],
            vec![],
        ] {
            update(
                rows.clone(),
                expected.clone(),
                |a, b| a.0 == b.0,
                |_| panic!("model replaced"),
            );
            assert_eq!(rows.iter().collect::<Vec<_>>(), expected);
        }
    }
}
