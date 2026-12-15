//! Connect the live zipline registry at corroborated, unambiguous 3D joins.
use super::super::zipline_path::{MAX_JOIN_GAP, same_join};
use super::ZiplineTrack;
use std::collections::HashMap;

fn cell(point: [f64; 3]) -> [i32; 3] {
    point.map(|axis| (axis / MAX_JOIN_GAP).floor() as i32)
}

fn neighbor(
    points: &[[f64; 3]],
    cells: &HashMap<[i32; 3], Vec<usize>>,
    endpoint: usize,
) -> Option<usize> {
    let join = points[endpoint];
    let [x, y, z] = cell(join);
    let mut match_at = None;
    for a in x - 1..=x + 1 {
        for b in y - 1..=y + 1 {
            for c in z - 1..=z + 1 {
                if let Some(candidates) = cells.get(&[a, b, c]) {
                    for &candidate in candidates {
                        if endpoint / 2 != candidate / 2
                            && same_join(join, points[candidate])
                            && match_at.replace(candidate).is_some()
                        {
                            return None;
                        }
                    }
                }
            }
        }
    }
    match_at
}

fn root(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

pub(super) fn components(tracks: &[ZiplineTrack]) -> HashMap<u64, usize> {
    let points: Vec<_> = tracks.iter().flat_map(|track| track.ends).collect();
    let mut cells: HashMap<_, Vec<_>> = HashMap::new();
    for (index, &point) in points.iter().enumerate() {
        cells.entry(cell(point)).or_default().push(index);
    }
    let neighbors: Vec<_> = (0..points.len()).map(|i| neighbor(&points, &cells, i)).collect();
    let mut parents: Vec<_> = (0..tracks.len()).collect();
    for (a, b) in neighbors.iter().copied().enumerate() {
        if let Some(b) = b
            && a < b
            && neighbors[b] == Some(a)
        {
            let a = root(&mut parents, a / 2);
            let b = root(&mut parents, b / 2);
            parents[b] = a;
        }
    }
    tracks.iter().enumerate().map(|(i, track)| (track.actor, root(&mut parents, i))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_lines_join_in_both_directions_and_stop_at_branches() {
        let track = |actor, a, b| ZiplineTrack {
            actor,
            ends: [a, b],
        };
        let points = [
            [-800., 0., 0.],
            [-400., 0., 0.],
            [-5., 0., 0.],
            [400., 0., 0.],
            [800., 0., 0.],
            [1200., 0., 0.],
            [800., 400., 0.],
            [-5., 0., 100.],
        ];
        let tracks = [
            track(1, points[0], points[1]),
            track(2, points[2], points[1]),
            track(3, [5., 0., 0.], points[3]),
            track(4, points[3], points[4]),
            track(5, points[4], points[5]),
            track(6, points[4], points[6]),
            track(7, points[7], [400., 0., 100.]),
        ];
        let lines = components(&tracks);
        assert!((1..=4).all(|id| lines[&id] == lines[&3]));
        assert_ne!(lines[&5], lines[&3]);
        assert_ne!(lines[&6], lines[&3]);
        assert_ne!(lines[&7], lines[&3]);
    }
}
