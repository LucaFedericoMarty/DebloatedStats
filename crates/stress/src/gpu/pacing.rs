//! Decisions that keep the desktop usable and the driver calm: how much work to
//! send at once, which card to use, and how much of its memory.

use std::time::Duration;

/// The smallest piece, sent first on a card of unknown speed.
pub const SMALLEST: u32 = 8;
/// The most that graphics cards must accept at once.
pub const LARGEST: u32 = 65_535;

/// How long one piece should take.
const TARGET: Duration = Duration::from_millis(20);

/// How many workgroups to send next, after `current` of them took `took`.
///
/// Growing at most doubles, so even a wrong guess plans no more than twice the
/// target. Shrinking happens at once.
pub fn next_size(current: u32, took: Duration) -> u32 {
    let factor = if took.is_zero() {
        2.0
    } else {
        TARGET.as_secs_f64() / took.as_secs_f64()
    };
    let next = f64::from(current) * factor.min(2.0);
    (next.round() as u32).clamp(1, LARGEST)
}

/// Chooses the size of each piece from the times of the latest ones.
///
/// A single time can be far too short: if our thread wakes up late, several
/// pieces are already done, and all but the first seem to have taken no time. So
/// the slowest of the latest pieces decides.
#[derive(Default)]
pub struct Pacer {
    /// Seconds per workgroup of the latest pieces.
    latest: [f64; 4],
    turn: usize,
}

impl Pacer {
    pub fn next(&mut self, current: u32, took: Duration) -> u32 {
        self.latest[self.turn] = took.as_secs_f64() / f64::from(current.max(1));
        self.turn = (self.turn + 1) % self.latest.len();
        let slowest = self.latest.into_iter().fold(0.0, f64::max);
        next_size(
            current,
            Duration::from_secs_f64(slowest * f64::from(current)),
        )
    }
}

/// How many bytes to fill, given the free graphics memory. A power of two.
pub fn memory_size(free: Option<u64>) -> u64 {
    const LEAST: u64 = 64 << 10;
    const MOST: u64 = 1 << 30;
    const UNSURE: u64 = 16 << 20;
    let quarter = free.map_or(UNSURE, |free| free / 4).clamp(LEAST, MOST);
    1 << quarter.ilog2()
}

/// What is known about a graphics card before using it.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub name: String,
    pub pci_address: String,
    /// Not a real card, but a program that pretends to be one on the CPU.
    pub software: bool,
}

/// Finds the card whose temperature is being watched.
pub fn choose(cards: &[Card], pci_address: &str) -> Result<usize, String> {
    // A card without an address can never be the watched one.
    let found = cards
        .iter()
        .position(|card| !card.pci_address.is_empty() && card.pci_address == pci_address)
        .ok_or_else(|| format!("Vulkan offers no graphics card at {pci_address:?}"))?;
    if cards[found].software {
        return Err(format!(
            "{} is software, not a graphics card",
            cards[found].name
        ));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;
    const MIB: u64 = 1 << 20;

    /// Sizes and times on a card that needs this long per workgroup.
    fn run(per_group: Duration, pieces: usize) -> Vec<(u32, Duration)> {
        let mut size = SMALLEST;
        let mut pacer = Pacer::default();
        (0..pieces)
            .map(|_| {
                let piece = (size, per_group * size);
                size = pacer.next(piece.0, piece.1);
                piece
            })
            .collect()
    }

    #[test]
    fn pieces_settle_near_20_ms_on_slow_and_fast_cards() {
        for nanoseconds in [400, 5_000, 80_000, 1_000_000] {
            let pieces = run(Duration::from_nanos(nanoseconds), 40);
            let (_, last) = pieces[39];
            assert!(
                (MS(15)..=MS(27)).contains(&last),
                "{nanoseconds} ns: {last:?}"
            );
        }
    }

    #[test]
    fn growing_never_plans_a_long_piece() {
        for nanoseconds in [400, 5_000, 80_000, 1_000_000] {
            for (size, took) in run(Duration::from_nanos(nanoseconds), 40) {
                assert!(
                    took < MS(100),
                    "{nanoseconds} ns: {size} groups took {took:?}"
                );
            }
        }
    }

    #[test]
    fn waking_up_late_never_makes_pieces_long() {
        // Plays through what gpu/mod.rs does: two pieces wait at a time, and the
        // thread that reads their results sometimes wakes up late. Then both are
        // done, and the second seems to have taken no time at all.
        for late in [5, 30, 60, 150, 400].map(MS) {
            let per_group = Duration::from_nanos(2_000);
            let mut pacer = Pacer::default();
            let mut sizes = [SMALLEST; 2];
            let mut done = [per_group * SMALLEST, per_group * SMALLEST * 2];
            let (mut now, mut last_done) = (Duration::ZERO, Duration::ZERO);
            for i in 0..400 {
                let slot = i % 2;
                now = now.max(done[slot]) + if slot == 0 { late } else { Duration::ZERO };
                sizes[slot] = pacer.next(sizes[slot], now - last_done);
                last_done = now;
                let real = per_group * sizes[slot];
                assert!(real < MS(100), "late by {late:?}: piece {i} takes {real:?}");
                done[slot] = now.max(done[1 - slot]) + real;
            }
        }
    }

    #[test]
    fn a_slow_piece_shrinks_the_next_one_at_once() {
        assert_eq!(next_size(1000, MS(200)), 100);
        assert_eq!(next_size(1000, MS(40)), 500);
    }

    #[test]
    fn a_fast_piece_at_most_doubles() {
        assert_eq!(next_size(1000, MS(1)), 2000);
        assert_eq!(next_size(1000, Duration::ZERO), 2000);
    }

    #[test]
    fn sizes_stay_within_what_cards_accept() {
        assert_eq!(next_size(LARGEST, MS(1)), LARGEST);
        assert_eq!(next_size(1, Duration::from_secs(60)), 1);
        assert_eq!(next_size(0, MS(1)), 1);
    }

    #[test]
    fn uses_a_quarter_of_the_free_memory_up_to_one_gib() {
        assert_eq!(memory_size(Some(8192 * MIB)), 1024 * MIB);
        assert_eq!(memory_size(Some(4096 * MIB)), 1024 * MIB);
        assert_eq!(memory_size(Some(4095 * MIB)), 512 * MIB);
        assert_eq!(memory_size(Some(1000 * MIB)), 128 * MIB);
    }

    #[test]
    fn uses_very_little_memory_if_unsure() {
        assert_eq!(memory_size(None), 16 * MIB);
        assert_eq!(memory_size(Some(0)), 64 * 1024);
    }

    fn card(pci_address: &str, software: bool) -> Card {
        Card {
            name: "A card".into(),
            pci_address: pci_address.into(),
            software,
        }
    }

    #[test]
    fn picks_the_card_that_is_being_watched() {
        let cards = [card("0000:01:00.0", false), card("0000:03:00.0", false)];
        assert_eq!(choose(&cards, "0000:03:00.0"), Ok(1));
        assert_eq!(choose(&cards, "0000:01:00.0"), Ok(0));
    }

    #[test]
    fn never_heats_a_card_nobody_is_watching() {
        let cards = [card("0000:01:00.0", false), card("", false)];
        for watched in ["0000:03:00.0", ""] {
            assert!(choose(&cards, watched).is_err(), "{watched:?}");
        }
        assert!(choose(&[], "0000:03:00.0").is_err());
    }

    #[test]
    fn refuses_software_that_pretends_to_be_a_card() {
        let error = choose(&[card("0000:03:00.0", true)], "0000:03:00.0").unwrap_err();
        assert!(error.contains("software"), "{error}");
    }
}
