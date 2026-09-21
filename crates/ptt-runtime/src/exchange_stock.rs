//! Purpose is independent of the in-game tab. A ritual reward can be a ticket,
//! an experience aid or a crafting input; the tab alone cannot decide that.

use ptt_core::Game;
use ptt_settings::MarketTuning;
use ptt_trade_domain::{MarketAssetId, Ratio};
use ptt_workflows::{StockThresholds, StockUse};

const CORE_CRAFTS: &[&str] = &[
    "chaos-orb",
    "divine-orb",
    "exalted-orb",
    "fracturing-orb",
    "hinekoras-lock",
    "mirror-of-kalandra",
];

// Conservative allowlist for equipment crafting. Unknown/new rewards stay inspectable
// in the all-purpose view, but do not acquire a consumption claim from their category.
const POE2_CRAFTS: &[&str] = &[
    "greater-exalted-orb",
    "perfect-exalted-orb",
    "greater-chaos-orb",
    "perfect-chaos-orb",
    "greater-regal-orb",
    "perfect-regal-orb",
    "regal-orb",
    "vaal-orb",
    "orb-of-alchemy",
    "orb-of-chance",
    "orb-of-annulment",
    "augmentation-orb",
    "transmutation-orb",
    "greater-augmentation-orb",
    "perfect-augmentation-orb",
    "greater-transmutation-orb",
    "perfect-transmutation-orb",
    "broken-jawbone",
    "preserved-jawbone",
    "ancient-jawbone",
    "broken-rib",
    "preserved-rib",
    "ancient-rib",
    "broken-clavicle",
    "preserved-clavicle",
    "ancient-clavicle",
    "altered-collarbone",
    "omen-of-abyssal-echoes",
    "omen-of-the-sovereign",
    "omen-of-the-liege",
    "omen-of-the-blackblooded",
    "omen-of-putrefaction",
    "omen-of-light",
    "omen-of-sinistral-necromancy",
    "omen-of-dextral-necromancy",
    "omen-of-sinistral-exaltation",
    "omen-of-dextral-exaltation",
    "omen-of-catalysing-exaltation",
    "omen-of-whittling",
    "omen-of-sinistral-erasure",
    "omen-of-dextral-erasure",
    "omen-of-sinistral-annulment",
    "omen-of-dextral-annulment",
    "omen-of-chance",
    "omen-of-the-ancients",
    "omen-of-dextral-crystallisation",
    "omen-of-sinistral-crystallisation",
    "omen-of-greater-exaltation",
    "omen-of-sinistral-alchemy",
    "omen-of-dextral-alchemy",
    "omen-of-sinistral-coronation",
    "omen-of-dextral-coronation",
    "omen-of-homogenising-coronation",
    "omen-of-corruption",
    "omen-of-homogenising-exaltation",
    "omen-of-greater-annulment",
];

pub fn stock_use(game: Game, id: &MarketAssetId, tuning: &MarketTuning) -> StockUse {
    if tuning
        .settlement_assets
        .iter()
        .any(|slug| slug.replace('_', "-") == id.as_str())
    {
        StockUse::Settlement
    } else if CORE_CRAFTS.contains(&id.as_str())
        || (game == Game::Poe2 && POE2_CRAFTS.contains(&id.as_str()))
    {
        StockUse::RepeatCrafting
    } else {
        StockUse::Other
    }
}

pub fn stock_minimum(value: &str) -> Option<Ratio> {
    Ratio::parse(&format!("{}:1", value.trim())).ok()
}

pub fn stock_thresholds(tuning: &MarketTuning, anchor: &MarketAssetId) -> StockThresholds {
    StockThresholds {
        minimum_price: tuning
            .exchange
            .analysis_min_prices
            .get(anchor.as_str())
            .and_then(|value| stock_minimum(value)),
        discount_bps: tuning.exchange.analysis_discount_bps.clamp(100, 9_000),
        minimum_daily_units: tuning.exchange.analysis_min_daily_units,
    }
}

#[cfg(test)]
mod use_tests {
    use super::*;

    #[test]
    fn crafting_allowlist_is_real_and_does_not_swallow_tickets_or_experience_omens() {
        let catalog = ptt_catalog::poe2();
        let mut seen = std::collections::BTreeSet::new();
        for id in CORE_CRAFTS.iter().chain(POE2_CRAFTS) {
            assert!(
                catalog.by_id(&id.replace('-', "_")).is_some(),
                "unknown {id}"
            );
            assert!(seen.insert(id), "duplicate {id}");
        }
        let tuning = MarketTuning::default();
        for id in [
            "head-of-the-king",
            "kulemaks-invitation",
            "omen-of-amelioration",
            "omen-of-refreshment",
        ] {
            assert_eq!(
                stock_use(Game::Poe2, &MarketAssetId::try_new(id).unwrap(), &tuning),
                StockUse::Other
            );
        }
    }

    #[test]
    fn changing_anchor_does_not_reinterpret_the_divine_floor() {
        let mut tuning = MarketTuning::default();
        let d = MarketAssetId::try_new("divine-orb").unwrap();
        let e = MarketAssetId::try_new("exalted-orb").unwrap();
        assert_eq!(
            stock_thresholds(&tuning, &d).minimum_price,
            Some(Ratio::parse("1:1").unwrap())
        );
        assert!(stock_thresholds(&tuning, &e).minimum_price.is_none());
        tuning
            .exchange
            .analysis_min_prices
            .insert("exalted-orb".into(), "500".into());
        assert_eq!(
            stock_thresholds(&tuning, &e).minimum_price,
            Some(Ratio::parse("500:1").unwrap())
        );
        assert_eq!(
            stock_thresholds(&tuning, &d).minimum_price,
            Some(Ratio::parse("1:1").unwrap())
        );
    }
}
