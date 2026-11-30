//! Turns the routes of a session into the tracks and vias the board gains.
//!
//! The session returns the protected wiring of the export along with the router's own,
//! so copper that only repeats a track or via already on the board is left out, and the
//! board's items stay as they are, with their UUIDs and locks. A session that doesn't
//! return every protected item is refused, since the router then routed as if that
//! copper weren't there.

use std::collections::HashSet;

use tron_core::geometry::point_segment_distance;
use tron_core::{Board, Nm, Point, Track, Via};
use uuid::Uuid;

use crate::dsn::{Export, ViaKind};
use crate::ses::{SesPadstack, SessionFile};

/// How far apart, in nanometers, two points of copper may be and still be the same
/// point: twice the session's 0.1 µm grid.
const TOLERANCE: f64 = 200.0;

const DROPPED: &str = "The autorouter didn't keep the existing tracks and vias, so its result \
                       was discarded. Undo any recent edits and autoroute again.";

/// The copper the router adds to a board.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Routing {
    pub tracks: Vec<Track>,
    pub vias: Vec<Via>,
}

/// The tracks and vias `session` adds to `board`, which `export` wrote for the router,
/// with UUIDs from `fresh`. Fails with a message for the user when the session names a
/// net, layer, or via the export didn't, or dropped protected copper.
pub fn routing(
    board: &Board,
    export: &Export,
    session: &SessionFile,
    fresh: &mut impl FnMut() -> Uuid,
) -> Result<Routing, String> {
    let protected: HashSet<Uuid> = export.protected.iter().copied().collect();
    let mut old_tracks = board.tracks();
    old_tracks.retain(|track| protected.contains(&track.uuid));
    let mut old_vias = board.vias();
    old_vias.retain(|via| protected.contains(&via.uuid));

    let mut tracks: Vec<Track> = Vec::new();
    let mut vias: Vec<Via> = Vec::new();
    for net in &session.nets {
        let Some(board_net) = export.nets.get(&net.name) else {
            return Err(format!(
                "The autorouter returned the net \"{}\", which the board doesn't have.",
                net.name
            ));
        };
        for wire in &net.wires {
            if !export.copper.contains(&wire.layer) {
                return Err(format!(
                    "The autorouter routed on \"{}\", which isn't a copper layer of the board.",
                    wire.layer
                ));
            }
            for pair in wire.points.windows(2) {
                if pair[0] == pair[1] {
                    continue;
                }
                tracks.push(Track {
                    uuid: Uuid::nil(),
                    start: pair[0],
                    end: pair[1],
                    width: wire.width,
                    layer: wire.layer.clone(),
                    net: Some(board_net.clone()),
                    locked: false,
                });
            }
        }
        for via in &net.vias {
            let kind = via_kind(export, &session.padstacks, &via.padstack)?;
            vias.push(Via {
                uuid: Uuid::nil(),
                position: via.position,
                size: kind.size,
                drill: kind.drill,
                layers: kind.layers,
                net: Some(board_net.clone()),
            });
        }
    }

    let kept_tracks = old_tracks
        .iter()
        .all(|old| tracks.iter().any(|track| kept(old, track)));
    let kept_vias = old_vias
        .iter()
        .all(|old| vias.iter().any(|via| same_via(old, via)));
    if !kept_tracks || !kept_vias {
        return Err(DROPPED.to_owned());
    }

    tracks.retain(|track| !old_tracks.iter().any(|old| repeats(track, old)));
    vias.retain(|via| !old_vias.iter().any(|old| same_via(old, via)));
    let mut seen = HashSet::new();
    tracks.retain(|track| seen.insert(track_key(track)));
    let mut seen = HashSet::new();
    vias.retain(|via| seen.insert(via_key(via)));
    for track in &mut tracks {
        track.uuid = fresh();
    }
    for via in &mut vias {
        via.uuid = fresh();
    }
    Ok(Routing { tracks, vias })
}

/// The via a session padstack named `name` stands for: one the export named, or else a
/// round one from the session's library with the default drill.
fn via_kind(export: &Export, padstacks: &[SesPadstack], name: &str) -> Result<ViaKind, String> {
    if let Some(kind) = export.vias.get(name) {
        return Ok(kind.clone());
    }
    let unknown = || format!("The autorouter placed a via \"{name}\" that Tron can't make.");
    let padstack = padstacks
        .iter()
        .find(|padstack| padstack.name == name)
        .ok_or_else(unknown)?;
    let size = padstack.diameter.ok_or_else(unknown)?;
    let indices: Vec<usize> = padstack
        .layers
        .iter()
        .filter_map(|layer| export.copper.iter().position(|copper| copper == layer))
        .collect();
    let (Some(&first), Some(&last)) = (indices.iter().min(), indices.iter().max()) else {
        return Err(unknown());
    };
    let drill = export.default_via.drill;
    if first == last || drill >= size {
        return Err(unknown());
    }
    Ok(ViaKind {
        size,
        drill,
        layers: (export.copper[first].clone(), export.copper[last].clone()),
    })
}

/// How far `point` is from the centerline of `track`.
fn distance(point: Point, track: &Track) -> f64 {
    point_segment_distance(point, track.start, track.end)
}

/// The point halfway along `track`.
fn midpoint(track: &Track) -> Point {
    let half = |a: Nm, b: Nm| Nm(a.0 + (b.0 - a.0) / 2);
    let x = half(track.start.x, track.end.x);
    let y = half(track.start.y, track.end.y);
    Point::new(x, y)
}

/// Whether the router returned `old` as `track`, or a piece of it: the same layer and net,
/// running through its midpoint. Its ends may have moved onto the centers of the pads
/// they touch.
fn kept(old: &Track, track: &Track) -> bool {
    track.layer == old.layer
        && track.net == old.net
        && distance(midpoint(old), track) <= TOLERANCE.max(old.width.0 as f64 / 2.0)
}

/// Whether `track` adds no copper to `old`: the same layer, net, and width, with both
/// ends within `old`.
fn repeats(track: &Track, old: &Track) -> bool {
    let reach = TOLERANCE.max(old.width.0 as f64 / 2.0);
    track.layer == old.layer
        && track.net == old.net
        && track.width == old.width
        && distance(track.start, old) <= reach
        && distance(track.end, old) <= reach
}

/// Whether `via` is `old`, returned by the router.
fn same_via(old: &Via, via: &Via) -> bool {
    let dx = (via.position.x.0 - old.position.x.0) as f64;
    let dy = (via.position.y.0 - old.position.y.0) as f64;
    let close = dx.hypot(dy) <= TOLERANCE;
    via.net == old.net && via.layers == old.layers && close
}

/// What makes two tracks the same, whichever way they run.
fn track_key(track: &Track) -> (Point, Point, Nm, String, Option<String>) {
    let (a, b) = if (track.start.x, track.start.y) <= (track.end.x, track.end.y) {
        (track.start, track.end)
    } else {
        (track.end, track.start)
    };
    (a, b, track.width, track.layer.clone(), track.net.clone())
}

/// What makes two vias the same.
fn via_key(via: &Via) -> (Point, (String, String)) {
    (via.position, via.layers.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track from `start` to `end` in millimeters on `F.Cu`, net `A`.
    fn track(start: (i64, i64), end: (i64, i64)) -> Track {
        let mm = |(x, y): (i64, i64)| Point::new(Nm(x * 1_000_000), Nm(y * 1_000_000));
        Track {
            uuid: Uuid::nil(),
            start: mm(start),
            end: mm(end),
            width: Nm(250_000),
            layer: "F.Cu".to_owned(),
            net: Some("A".to_owned()),
            locked: false,
        }
    }

    #[test]
    fn pieces_of_a_kept_track_repeat_it() {
        let old = track((0, 0), (10, 0));
        let piece = track((4, 0), (10, 0));
        assert!(kept(&old, &track((0, 0), (5, 0))));
        assert!(repeats(&piece, &old));
        assert!(!repeats(&track((4, 0), (12, 0)), &old));
        let mut other_net = piece.clone();
        other_net.net = Some("B".to_owned());
        assert!(!repeats(&other_net, &old));
        assert!(!kept(&old, &other_net));
        assert!(!kept(&old, &track((6, 0), (10, 0))));
    }

    #[test]
    fn tracks_are_the_same_either_way_round() {
        let forward = track((0, 0), (3, 4));
        let backward = track((3, 4), (0, 0));
        assert_eq!(track_key(&forward), track_key(&backward));
        assert_ne!(track_key(&forward), track_key(&track((0, 0), (3, 5))));
    }
}
