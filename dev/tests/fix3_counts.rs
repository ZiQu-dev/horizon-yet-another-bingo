//! Counted item squares: the `many_*` challenges of the original (`count` in `objectives/challenge/many_*.json`).
//! A card rolls the number each square asks for; the square is achieved when the team holds that many; consume items
//! takes that many; the tile shows the count and ` x<count>` in its name.
use std::collections::HashMap;

use horizon_bingo::card_tile::TierLabel;
use horizon_bingo::server::objectives::{
    consumed_items, objective_of_key, roll_numbers, seen_items, team_achieves, to_tile, update_team, Ctx, Facts,
    Objective, Runtime, Square, Tags,
};
use horizon_bingo::server::types::{Card, Objective as CardSquare};

const P1: u128 = 1;
const COAL: &str = "minecraft:coal";
const WIND: &str = "minecraft:wind_charge";
const COAL_CHALLENGE: &str = "objective:yet-another-minecraft-bingo:challenge/many_coal";
const WIND_CHALLENGE: &str = "objective:yet-another-minecraft-bingo:challenge/many_wind_charges";

/// A player holding the given counts of items.
struct Bag(HashMap<String, u32>);

impl Bag {
    fn holding(item: &str, count: u32) -> Self {
        Bag(HashMap::from([(item.to_string(), count)]))
    }
}

impl Facts for Bag {
    fn held(&self, _uuid: u128, item: &str) -> u32 {
        self.0.get(item).copied().unwrap_or(0)
    }
    fn stat(&self, _uuid: u128, _stat_type: &str, _stat_name: Option<&str>) -> Option<i64> {
        None
    }
    fn advancement_done(&self, _uuid: u128, _id: &str) -> bool {
        false
    }
}

/// Whether the team of one player holding `bag` has the square `objective`.
fn holds(objective: &Objective, bag: &Bag) -> bool {
    let tags = Tags::new();
    let ctx = Ctx { facts: bag, tags: &tags };
    team_achieves(0, objective, &[P1], &ctx, &mut Runtime::default())
}

#[test]
fn coal_square_needs_the_rolled_count_of_coal() {
    // The original's `many_coal` asks for 4 to 32 coal; a card that rolled 12 keeps that number in its key.
    let objective = objective_of_key(&format!("{COAL_CHALLENGE}@12")).expect("many_coal is in the catalog");
    assert_eq!(objective, Objective::Count { item: COAL.to_string(), count: 12 });
    assert!(!holds(&objective, &Bag::holding(COAL, 11)));
    assert!(holds(&objective, &Bag::holding(COAL, 12)));
    assert!(holds(&objective, &Bag::holding(COAL, 20)));
}

#[test]
fn rolled_counts_come_from_the_original_ranges_and_options() {
    let squares = |key: &str| CardSquare { item: key.to_string(), tier: TierLabel::D };
    let mut card = Card { squares: (0..25).map(|i| squares(if i % 2 == 0 { COAL_CHALLENGE } else { WIND_CHALLENGE })).collect() };
    for seed in [1u64, 7, 99, 12345] {
        roll_numbers(seed, &mut card, 0..25);
        for (index, square) in card.squares.iter().enumerate() {
            let Some(Objective::Count { item, count }) = objective_of_key(&square.item) else {
                panic!("square {index} ({}) is not a counted item", square.item)
            };
            if index % 2 == 0 {
                assert_eq!(item, COAL);
                assert!((4..=32).contains(&count), "coal count {count} outside 4..=32");
            } else {
                assert_eq!(item, WIND);
                assert!([4, 8, 12, 16].contains(&count), "wind charge count {count} is not one of the options");
            }
        }
    }
}

#[test]
fn consume_items_takes_the_whole_count() {
    let objective = Objective::Count { item: COAL.to_string(), count: 12 };
    let tags = Tags::new();
    let enough = HashMap::from([(COAL.to_string(), 12u32)]);
    assert_eq!(consumed_items(&objective, &enough, &tags), vec![COAL.to_string(); 12]);
    let short = HashMap::from([(COAL.to_string(), 11u32)]);
    assert!(consumed_items(&objective, &short, &tags).is_empty());
    assert_eq!(seen_items(&objective, &tags), vec![COAL.to_string()]);
}

#[test]
fn inventory_mode_drops_the_square_below_the_count_and_standard_keeps_it() {
    let squares = vec![Square { objective: Objective::Count { item: COAL.to_string(), count: 12 }, tier: TierLabel::D }];
    let tags = Tags::new();
    for (inventory_mode, expect_kept) in [(true, false), (false, true)] {
        let mut found = Vec::new();
        let mut runtime = Runtime::default();
        let have_12 = Bag::holding(COAL, 12);
        let ctx = Ctx { facts: &have_12, tags: &tags };
        update_team(&squares, &mut found, &[P1], &ctx, &mut runtime, inventory_mode);
        assert_eq!(found, vec![0]);
        let have_11 = Bag::holding(COAL, 11);
        let ctx = Ctx { facts: &have_11, tags: &tags };
        update_team(&squares, &mut found, &[P1], &ctx, &mut runtime, inventory_mode);
        assert_eq!(!found.is_empty(), expect_kept, "inventory mode {inventory_mode}");
    }
}

#[test]
fn tile_shows_the_count_and_the_count_in_its_name() {
    let square = Square { objective: Objective::Count { item: COAL.to_string(), count: 12 }, tier: TierLabel::D };
    let tags = Tags::new();
    let tile = to_tile("bingo_red", &square, 0, false, &|_: &str| Some(7), &tags);
    let stack = tile.image.item.expect("the tile has the item");
    assert_eq!(stack.count, 12);
    assert_eq!(stack.item, 7);
    let name = format!("{:?}", tile.name.expect("the tile has a name"));
    assert!(name.contains(" x12"), "name {name} lacks the count");

    let single = Square { objective: Objective::Count { item: COAL.to_string(), count: 1 }, tier: TierLabel::D };
    let tile = to_tile("bingo_red", &single, 0, false, &|_: &str| Some(7), &tags);
    assert_eq!(tile.image.item.expect("the tile has the item").count, 1);
    assert!(!format!("{:?}", tile.name.expect("a name")).contains(" x1"));
}
