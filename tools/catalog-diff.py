"""Reconciles the POE2 catalogue against the official sources, so a new season
needs no screenshots.

Three sources, each trusted for one thing only (see docs/CORE-TRADING-MODEL.md,
"1.0 目录：来源从截图换成官方交易站"):

- the trade site's static data, in English and Traditional Chinese — names;
- the official exchange's hourly files — whether an item really trades in the
  in-game exchange, keyed by Metadata path;
- POE2DB item pages — which path is which item. This script cannot read them
  for you: an unmapped path is printed with its volume, and the pairing is
  looked up by hand, because path names lie (CurrencyAddModToRare is the
  Exalted Orb).

Read-only: it prints what differs and never edits the repository.

Usage:
    python tools/catalog-diff.py                      # last 24 published hours
    python tools/catalog-diff.py --hours 48
    python tools/catalog-diff.py --league "Conquerors of Wraeclast"
    python tools/catalog-diff.py --static-dir D --cdn-dir D [--cdn-dir D2]  # offline copies
    python tools/catalog-diff.py --out DIR            # also write JSON there
"""

import argparse
import glob
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from collections import Counter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MASTER = os.path.join(ROOT, "crates/ptt-catalog/data/poe2/currency_master.zh_tw.json")
ORDER = os.path.join(ROOT, "crates/ptt-catalog/data/poe2/transcription-order.json")
PATHS = os.path.join(ROOT, "crates/ptt-exchange-history/data/poe2/ggg_paths.json")

STATIC = {
    "en": "https://www.pathofexile.com/api/trade2/data/static",
    "zh": "https://pathofexile.tw/api/trade2/data/static",
}
HOURLY = "https://web.poecdn.com/api/currency-exchange/poe2/{}"
# The trade site answers a bare urllib request with 403.
USER_AGENT = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/131.0 Safari/537.36"
)

# Trade-site groups that are deliberately not in the catalogue. Waystones are
# bulk-exchanged on the site but never once appeared in the in-game exchange's
# hourly files, and the OCR only ever reads the in-game exchange.
EXCLUDED_GROUPS = {"Waystones": "only bulk-traded on the site; no Waystone path has ever traded in the in-game exchange"}
# Leagues that are always around and never the one being reconciled.
PERMANENT_LEAGUES = {"Standard", "Hardcore", "Early Access", "HC Early Access"}

# Known, deliberate differences between the site and the catalogue, so a clean
# run says "nothing to do" instead of repeating them every season.
KNOWN_ALIAS_SPELLINGS = {
    # The site writes 抺, the game client 抹; the site spelling is an alias.
    "omen_of_sinistral_erasure",
    "omen_of_dextral_erasure",
}


def squash(text):
    """Traditional Chinese names are compared with all whitespace removed,
    the same canonical form the recogniser uses."""
    return re.sub(r"\s+", "", text)


def loose(text):
    """Drops case, whitespace and brackets: "Uncut Support Gem (Level 1)" and
    "Uncut Support Gem Level 1" read as one spelling, and listing all 42 such
    pairs every season would bury the renames that matter."""
    return re.sub(r"[\s()（）]", "", text).lower()


def fetch_json(url):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)


def load_json(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def static_data(static_dir):
    if static_dir:
        return {
            "en": load_json(os.path.join(static_dir, "static_www.pathofexile.com.json")),
            "zh": load_json(os.path.join(static_dir, "static_pathofexile.tw.json")),
        }
    return {language: fetch_json(url) for language, url in STATIC.items()}


def site_entries(static):
    """Flattens both languages into one row per item. The two sites share ids
    and order; an assertion rather than a silent zip, because a drift there
    would pair every name with its neighbour's translation."""
    rows, excluded = [], Counter()
    for group_en, group_zh in zip(static["en"]["result"], static["zh"]["result"]):
        assert group_en["id"] == group_zh["id"], (group_en["id"], group_zh["id"])
        entries_zh = {entry["id"]: entry for entry in group_zh["entries"]}
        for entry in group_en["entries"]:
            # "sep" rows are section headings inside a group, not items.
            if entry["id"] == "sep" or not entry.get("text"):
                continue
            if group_en["id"] in EXCLUDED_GROUPS:
                excluded[group_en["id"]] += 1
                continue
            zh = entries_zh.get(entry["id"], {}).get("text", "")
            rows.append({
                "trade_id": entry["id"],
                "group": group_en["id"],
                "group_zh": group_zh["label"],
                "name_en": entry["text"],
                "name_zh_tw": zh,
            })
    groups = [(group["id"], group["label"], len(group["entries"])) for group in static["en"]["result"]]
    return rows, excluded, groups


def hourly_files(hours, cdn_dirs):
    if cdn_dirs:
        # Hourly files are named by their unix hour, so a plain sort is a time sort.
        files = sorted(
            (path for folder in cdn_dirs for path in glob.glob(os.path.join(folder, "*.json"))),
            key=os.path.basename,
        )
        return [load_json(path) for path in (files[-hours:] if hours else files)]
    hours = hours or 24
    # Files are published an hour or two late: walk back from now and skip
    # the not-yet-published ones instead of guessing the delay.
    latest = int(time.time()) // 3600 * 3600
    found, misses = [], 0
    stamp = latest
    while len(found) < hours and misses < 6:
        try:
            found.append(fetch_json(HOURLY.format(stamp)))
        except urllib.error.HTTPError:
            if found:
                misses += 1
        stamp -= 3600
        if latest - stamp > (hours + 12) * 3600:
            break
    return found


def pick_league(files, league):
    counts = Counter(market["league"] for data in files for market in data["markets"])
    if league is None:
        candidates = [
            (count, name) for name, count in counts.items()
            if name not in PERMANENT_LEAGUES and not name.startswith("HC ")
        ]
        if not candidates:
            sys.exit("no seasonal league in these hours; pass --league")
        league = max(candidates)[1]
    # The hardcore twin trades the same items; reading both only widens the net.
    return {league, "HC " + league}, counts


def traded_paths(files, leagues):
    volume, listed = Counter(), Counter()
    for data in files:
        for market in data["markets"]:
            if market["league"] not in leagues:
                continue
            for path in market["market_pair"]:
                listed[path] += 1
            for path, amount in market["volume_traded"].items():
                volume[path] += amount
    return volume, listed


def catalogue():
    master = load_json(MASTER)
    order = {row["id"]: row["in_game_category"] for row in load_json(ORDER)}
    by_en, by_zh = {}, {}
    for asset in master:
        # Primary names first, so an alias never shadows another asset's name.
        by_en.setdefault(asset["name_en"].lower(), asset["id"])
        by_zh.setdefault(squash(asset["name_zh_tw"]), asset["id"])
    for asset in master:
        for alias in asset["aliases"]:
            by_en.setdefault(alias.lower(), asset["id"])
            by_zh.setdefault(squash(alias), asset["id"])
    return master, order, by_en, by_zh


def compare(rows, master, by_en, by_zh):
    primary = {asset["id"]: asset for asset in master}
    new, renamed, conflicts, via_alias, seen = [], [], [], [], set()
    for row in rows:
        hit_en = by_en.get(row["name_en"].lower())
        hit_zh = by_zh.get(squash(row["name_zh_tw"]))
        if hit_en and hit_zh and hit_en != hit_zh:
            conflicts.append({**row, "en_id": hit_en, "zh_id": hit_zh})
            seen.update((hit_en, hit_zh))
            continue
        asset_id = hit_en or hit_zh
        if asset_id is None:
            new.append(row)
            continue
        seen.add(asset_id)
        asset = primary[asset_id]
        if not (hit_en and hit_zh):
            renamed.append({**row, "id": asset_id, "catalog_en": asset["name_en"],
                            "catalog_zh_tw": asset["name_zh_tw"]})
        elif (loose(asset["name_en"]) != loose(row["name_en"])
              or loose(asset["name_zh_tw"]) != loose(row["name_zh_tw"])):
            via_alias.append({**row, "id": asset_id, "catalog_en": asset["name_en"],
                              "catalog_zh_tw": asset["name_zh_tw"],
                              "known": asset_id in KNOWN_ALIAS_SPELLINGS})
    return new, renamed, conflicts, via_alias, seen


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--hours", type=int, help="hourly files to read (default 24; offline: all)")
    parser.add_argument("--league", help="seasonal league; default: the busiest non-permanent one")
    parser.add_argument("--static-dir", help="read static_www.pathofexile.com.json / static_pathofexile.tw.json here")
    parser.add_argument("--cdn-dir", action="append", help="read hourly *.json files here instead of downloading (repeatable)")
    parser.add_argument("--out", help="also write the findings as JSON into this directory")
    args = parser.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")

    static = static_data(args.static_dir)
    rows, excluded, groups = site_entries(static)
    files = hourly_files(args.hours, args.cdn_dir)
    if not files:
        sys.exit("no hourly files")
    leagues, league_counts = pick_league(files, args.league)
    volume, listed = traded_paths(files, leagues)

    master, order, by_en, by_zh = catalogue()
    mapping = {row["path"]: row["asset_id"] for row in load_json(PATHS)}
    path_of = {}
    for path, asset_id in mapping.items():
        path_of.setdefault(asset_id, path)

    new, renamed, conflicts, via_alias, seen = compare(rows, master, by_en, by_zh)
    category_count = Counter(order.values())

    gone = []
    gems_unlisted = 0
    for asset in master:
        if asset["id"] in seen:
            continue
        if order[asset["id"]] == "寶石":
            # The site's LineageSupportGems group has shipped empty since 1.0;
            # absence there says nothing about the gem.
            gems_unlisted += 1
            continue
        path = path_of.get(asset["id"])
        if path is None:
            state = "no mapped path"
        elif volume[path] > 0:
            state = f"STILL TRADED ({volume[path]} in {len(files)}h)"
        elif listed[path] > 0:
            state = f"listed, no trades ({listed[path]} markets)"
        else:
            state = "not seen"
        gone.append({"id": asset["id"], "category": order[asset["id"]], "name_en": asset["name_en"],
                     "name_zh_tw": asset["name_zh_tw"], "state": state, "path": path})

    unmapped = sorted(
        ({"path": path, "volume": volume[path], "markets": listed[path]}
         for path in set(volume) | set(listed) if path not in mapping),
        key=lambda row: (-row["volume"], -row["markets"], row["path"]))
    dangling = sorted({asset_id for asset_id in mapping.values()} - {asset["id"] for asset in master})

    print(f"league: {' + '.join(sorted(leagues))}  ({len(files)} hourly files, "
          f"{sum(league_counts[name] for name in leagues)} market rows)")
    print(f"catalogue: {len(master)} assets in {len(category_count)} categories; "
          f"mapping: {len(mapping)} paths")
    print(f"trade site: {len(rows)} items compared, groups: "
          + ", ".join(f"{gid} {count}" for gid, _, count in groups))
    print()

    print(f"== NEW on the site ({len(new)}) — not in the catalogue under either name")
    for row in new:
        print(f"  [{row['group']} / {row['group_zh']}] {row['name_en']} / {row['name_zh_tw']}  ({row['trade_id']})")
    print(f"\n== RENAMED ({len(renamed)}) — one language matches, the other does not")
    for row in renamed:
        print(f"  {row['id']}: site {row['name_en']} / {row['name_zh_tw']}"
              f"  catalogue {row['catalog_en']} / {row['catalog_zh_tw']}")
    print(f"\n== CONFLICTS ({len(conflicts)}) — English and Chinese name different assets")
    for row in conflicts:
        print(f"  {row['name_en']} -> {row['en_id']}, {row['name_zh_tw']} -> {row['zh_id']}")
    unknown_alias = [row for row in via_alias if not row["known"]]
    print(f"\n== SITE SPELLING IS AN ALIAS ({len(via_alias)}, {len(unknown_alias)} not yet explained)")
    for row in via_alias:
        tag = "known" if row["known"] else "CHECK"
        print(f"  [{tag}] {row['id']}: site {row['name_en']} / {row['name_zh_tw']}"
              f"  catalogue {row['catalog_en']} / {row['catalog_zh_tw']}")
    print(f"\n== UNMAPPED PATHS ({len(unmapped)}) — traded or listed, no catalogue id; look each up on POE2DB")
    for row in unmapped:
        print(f"  {row['volume']:>8} traded {row['markets']:>5} markets  {row['path']}")
    if dangling:
        print(f"\n== MAPPING POINTS AT MISSING IDS ({len(dangling)}): {', '.join(dangling)}")
    print(f"\n== NOT ON THE SITE ({len(gone)}) — kept in the catalogue; 'STILL TRADED' means the site merely omits it")
    for row in gone:
        print(f"  [{row['category']}] {row['id']} ({row['name_en']} / {row['name_zh_tw']}): {row['state']}")
    print(f"  plus {gems_unlisted} lineage support gems: the site lists none, so new ones only "
          "show up above as unmapped .../SupportGem* paths")
    print("\n== EXCLUDED GROUPS")
    for group, count in excluded.items():
        print(f"  {group} ({count} items): {EXCLUDED_GROUPS[group]}")
    leaked = [row["path"] for row in unmapped if "Waystone" in row["path"] or "MapKey" in row["path"]]
    if leaked:
        print(f"  WARNING: waystone-like paths are trading in the exchange now: {leaked}")

    if args.out:
        os.makedirs(args.out, exist_ok=True)
        report = {"leagues": sorted(leagues), "hours": len(files), "new": new, "renamed": renamed,
                  "conflicts": conflicts, "site_alias": via_alias, "unmapped": unmapped,
                  "dangling": dangling, "not_on_site": gone}
        path = os.path.join(args.out, "catalog-diff.json")
        with open(path, "w", encoding="utf-8") as handle:
            json.dump(report, handle, ensure_ascii=False, indent=2)
        print(f"\nwrote {path}")

    print(f"\nsummary: {len(new)} new / {len(renamed)} renamed / {len(conflicts)} conflicts / "
          f"{len(unknown_alias)} unexplained alias spellings / {len(unmapped)} unmapped")
    return 0


if __name__ == "__main__":
    sys.exit(main())
