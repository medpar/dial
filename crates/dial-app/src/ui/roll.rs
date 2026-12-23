//! How a figure changes: like SwiftUI's numeric text, character by character.

/// When the first character starts, and the next ones after it.
const START: f64 = 0.04;
const STEP: f64 = 0.087;
/// How long one takes until it lies still.
const LENGTH: f64 = 0.8;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Move {
    /// From its place in the old text to that in the new one.
    Stays(usize, usize),
    Leaves(usize),
    Comes(usize),
}

/// A character on its way, in heights of the character.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub rise: f64,
    pub scale: f64,
    pub alpha: f64,
    pub blur: f64,
}

/// What every character does, and when it starts.
pub fn moves(old: &str, new: &str) -> Vec<(Move, f64)> {
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let same = |n: &usize| a.get(*n).is_some_and(|c| Some(c) == b.get(*n));
    let head = (0..a.len()).take_while(same).count();
    let most = a.len().min(b.len()) - head;
    let tail = (1..=most)
        .take_while(|n| a[a.len() - n] == b[b.len() - n])
        .count();
    let when = |i: usize| START + i.saturating_sub(head) as f64 * STEP;
    let mut all: Vec<_> = (0..head).map(|i| (Move::Stays(i, i), 0.0)).collect();
    all.extend((head..a.len() - tail).map(|i| (Move::Leaves(i), when(i))));
    all.extend((head..b.len() - tail).map(|i| (Move::Comes(i), when(i))));
    all.extend((0..tail).map(|n| {
        let (from, to) = (a.len() - tail + n, b.len() - tail + n);
        (Move::Stays(from, to), when(to))
    }));
    all
}

/// How long all of them take.
pub fn length(moves: &[(Move, f64)]) -> f64 {
    moves.iter().map(|m| m.1).fold(0.0, f64::max) + LENGTH
}

/// From 0 to 1, a little too far and back.
pub fn spring(t: f64) -> f64 {
    const DAMPING: f64 = 0.57;
    let w = std::f64::consts::TAU / 0.385;
    let (t, fade) = (t.max(0.0), DAMPING * w);
    let turn = w * (1.0 - DAMPING * DAMPING).sqrt();
    1.0 - (-fade * t).exp() * ((turn * t).cos() + fade / turn * (turn * t).sin())
}

pub fn leaves(t: f64) -> Pose {
    let q = spring(t);
    Pose {
        rise: 0.5 * q,
        scale: 1.0 - 0.25 * q,
        alpha: (1.0 - q).clamp(0.0, 1.0).powf(1.7),
        blur: 0.11 * q.abs(),
    }
}

pub fn comes(t: f64) -> Pose {
    let q = spring(t);
    Pose {
        rise: -0.5 * (1.0 - q),
        scale: 0.75 + 0.25 * q,
        alpha: q.clamp(0.0, 1.0).powf(1.2),
        blur: 0.11 * (1.0 - q).abs(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Move::*;

    fn all(old: &str, new: &str) -> Vec<Move> {
        moves(old, new).into_iter().map(|m| m.0).collect()
    }

    #[test]
    fn only_what_changed_moves() {
        assert_eq!(all("7M", "7M"), [Stays(0, 0), Stays(1, 1)]);
        assert_eq!(
            all("10.7M", "11.9M"),
            [
                Stays(0, 0),
                Leaves(1),
                Leaves(2),
                Leaves(3),
                Comes(1),
                Comes(2),
                Comes(3),
                Stays(4, 4)
            ]
        );
        assert_eq!(
            all("99", "199"),
            [Comes(0), Stays(0, 1), Stays(1, 2)],
            "from the end"
        );
        assert_eq!(all("11", "111"), [Stays(0, 0), Stays(1, 1), Comes(2)]);
        assert_eq!(all("", "5"), [Comes(0)]);
        assert_eq!(all("5", ""), [Leaves(0)]);
    }

    #[test]
    fn everything_ends_where_it_belongs() {
        assert_eq!(spring(-1.0), 0.0);
        assert!(spring(0.25) > 1.0, "bounces");
        let end = comes(LENGTH);
        assert!(end.rise.abs() < 0.002 && (end.scale - 1.0).abs() < 0.002);
        assert!(end.alpha > 0.99 && leaves(LENGTH).alpha < 0.01);
    }
}
