use super::*;
use rand::{rngs::StdRng, SeedableRng};

const CATEGORIES: [&str; 6] = ["jav", "adult", "anime", "doujin", "asmr", "novel"];

/// 每个分类 60 条候选、三个站；每站前 10 条在热门榜上。
fn catalog() -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut id = 0;
    for category in CATEGORIES {
        for source in 0..3 {
            for n in 0..20 {
                id += 1;
                out.push(Candidate {
                    id,
                    category: category.to_owned(),
                    kind: match category {
                        "doujin" => "comic",
                        "asmr" => "voice",
                        "novel" => "novel",
                        _ => "video",
                    }
                    .to_owned(),
                    source: format!("{category}-{source}"),
                    tags: vec![
                        format!("t{}", n % 5),
                        if n % 4 == 0 { "巨乳" } else { "其他" }.to_owned(),
                    ],
                    region: String::new(),
                    skin: String::new(),
                    orientation: if n % 2 == 0 { "portrait" } else { "landscape" }.to_owned(),
                    hot_rank: (n < 10).then_some(n + 1),
                    hot_age_days: 0.0,
                    opens: 0,
                    likes: 0,
                    age_days: n as f32,
                });
            }
        }
    }
    out
}

fn counter(liked: f32, passed: f32, shown: f32) -> Counter {
    Counter {
        liked,
        passed,
        fatigue: 0.0,
        shown,
    }
}

/// 一个老用户：爱看 jav，也看 adult，其余平平。
fn veteran() -> Profile {
    let mut profile = Profile::default();
    profile
        .categories
        .insert("jav".into(), counter(30.0, 4.0, 80.0));
    profile
        .categories
        .insert("adult".into(), counter(12.0, 6.0, 60.0));
    profile
        .categories
        .insert("anime".into(), counter(3.0, 5.0, 40.0));
    profile
        .categories
        .insert("doujin".into(), counter(2.0, 4.0, 30.0));
    profile
        .categories
        .insert("asmr".into(), counter(1.0, 3.0, 20.0));
    profile.tags.insert("巨乳".into(), 3.0);
    profile
}

/// 跑很多屏，统计每个分类平均每屏几格，以及各种格子的数量。
struct Tally {
    per_category: BTreeMap<String, f32>,
    why: HashMap<Why, f32>,
    pages: Vec<Page>,
}

fn run(profile: &Profile, catalog: &[Candidate], limit: usize, pages: u64) -> Tally {
    let mut per_category: BTreeMap<String, f32> = BTreeMap::new();
    let mut why: HashMap<Why, f32> = HashMap::new();
    let mut all = Vec::new();
    for seed in 0..pages {
        let mut rng = StdRng::seed_from_u64(seed);
        let page = recommend(profile, catalog, limit, false, &mut rng);
        for pick in &page.picks {
            *per_category
                .entry(catalog[pick.index].category.clone())
                .or_default() += 1.0 / pages as f32;
            *why.entry(pick.why).or_default() += 1.0 / pages as f32;
        }
        all.push(page);
    }
    Tally {
        per_category,
        why,
        pages: all,
    }
}

#[test]
fn a_page_is_full_unique_and_repeatable() {
    let catalog = catalog();
    let profile = veteran();
    let page = |seed| {
        recommend(
            &profile,
            &catalog,
            30,
            false,
            &mut StdRng::seed_from_u64(seed),
        )
    };
    let first = page(1);
    assert_eq!(first.picks.len(), 30);
    let ids: HashSet<i64> = first
        .picks
        .iter()
        .map(|pick| catalog[pick.index].id)
        .collect();
    assert_eq!(ids.len(), 30, "一屏里不能有重复");
    assert_eq!(first, page(1), "同样的随机数要得到同样的一屏");
    assert_ne!(first.picks, page(2).picks, "换一组随机数应当换一屏");
    let explain = &first.explain;
    assert_eq!(
        explain.interest + explain.hot + explain.explore + explain.probe,
        30
    );
}

#[test]
fn new_users_mostly_get_hot_lists_spread_over_categories_and_sites() {
    let catalog = catalog();
    let tally = run(&Profile::default(), &catalog, 30, 200);
    let hot = tally.why[&Why::Hot];
    assert!(
        (23.0..=25.0).contains(&hot),
        "新用户每屏约 24 格热门，实际 {hot}"
    );
    // 各分类大致均分，没有主打。
    for category in CATEGORIES {
        let share = tally.per_category[category];
        assert!((4.5..=7.5).contains(&share), "{category} 每屏 {share} 格");
    }
    assert!(tally.pages.iter().all(|page| page.explain.main.is_none()));
    // 热门格子在站点之间轮着取：每个分类的三个站都出现。
    let page = &tally.pages[0];
    for category in CATEGORIES {
        let sources: HashSet<&str> = page
            .picks
            .iter()
            .filter(|pick| pick.why == Why::Hot && catalog[pick.index].category == category)
            .map(|pick| catalog[pick.index].source.as_str())
            .collect();
        assert!(sources.len() >= 3, "{category} 的热门只来自 {sources:?}");
    }
    // 取的确实是榜首那些。
    let ranks: Vec<i32> = page
        .picks
        .iter()
        .filter(|pick| pick.why == Why::Hot)
        .filter_map(|pick| catalog[pick.index].hot_rank)
        .collect();
    assert!(ranks.iter().all(|rank| *rank <= 4), "{ranks:?}");
}

#[test]
fn hot_share_shrinks_as_the_profile_fills_up() {
    let catalog = catalog();
    let mut previous = f32::MAX;
    for liked in [0.0, 5.0, 10.0, 20.0, 40.0] {
        let mut profile = Profile::default();
        profile
            .categories
            .insert("jav".into(), counter(liked, 0.0, liked));
        let hot = run(&profile, &catalog, 30, 60)
            .why
            .get(&Why::Hot)
            .copied()
            .unwrap_or(0.0);
        assert!(
            hot < previous || liked >= 20.0,
            "喜欢 {liked} 次时热门 {hot} 格"
        );
        previous = hot;
    }
    assert!(
        (1.5..=3.5).contains(&previous),
        "画像攒够后还留约 8% 的热门，实际 {previous}"
    );
}

#[test]
fn veterans_get_their_favourites_without_losing_the_rest() {
    let catalog = catalog();
    let tally = run(&veteran(), &catalog, 30, 300);
    let jav = tally.per_category["jav"];
    let adult = tally.per_category["adult"];
    assert!(jav > adult, "jav {jav} 应当多于 adult {adult}");
    assert!(
        adult > tally.per_category["asmr"],
        "{:?}",
        tally.per_category
    );
    assert!(jav <= 15.01, "同一个分类一屏不超过一半，实际 {jav}");
    for category in CATEGORIES {
        assert!(tally.per_category[category] >= 0.5, "{category} 不该消失");
    }
    assert!(tally
        .pages
        .iter()
        .all(|page| page.explain.main.as_deref().is_some()));
    assert!(tally.why[&Why::Explore] >= 1.0);
}

#[test]
fn ignored_categories_fade_gradually() {
    let catalog = catalog();
    // 同一个用户，对 asmr 的冷淡程度逐步加深：展示了不点，每次记 0.2 次“没兴趣”。
    let mut shares = Vec::new();
    for ignored in [0.0, 10.0, 20.0, 28.0] {
        let mut profile = veteran();
        profile
            .categories
            .insert("asmr".into(), counter(0.0, ignored * 0.2, ignored));
        shares.push(
            run(&profile, &catalog, 30, 300)
                .per_category
                .get("asmr")
                .copied()
                .unwrap_or(0.0),
        );
    }
    for pair in shares.windows(2) {
        assert!(pair[1] < pair[0], "越不点应当给得越少：{shares:?}");
    }
    assert!(shares[3] > 0.3, "还没到边缘化的程度时不该消失：{shares:?}");
}

#[test]
fn marginal_categories_only_come_back_as_probes_near_the_users_taste() {
    let catalog = catalog();
    let mut profile = veteran();
    // 展示了 40 次一次没点：a=0，b=8，估计值 0.1，低于边缘化的线。
    profile
        .categories
        .insert("asmr".into(), counter(0.0, 8.0, 40.0));
    assert!(profile.categories["asmr"].marginal());
    let pages = 400;
    let tally = run(&profile, &catalog, 30, pages);
    let mut probes = 0;
    for page in &tally.pages {
        assert_eq!(page.explain.marginal, ["asmr"]);
        let asmr: Vec<&Pick> = page
            .picks
            .iter()
            .filter(|pick| catalog[pick.index].category == "asmr")
            .collect();
        assert!(asmr.len() <= 1, "边缘化的分类一屏最多一格");
        for pick in asmr {
            assert_eq!(pick.why, Why::Probe, "只能以试水的身份出现");
            assert!(
                catalog[pick.index].tags.contains(&"巨乳".to_owned()),
                "试水要选贴近兴趣标签的"
            );
            probes += 1;
        }
    }
    let rate = probes as f32 / pages as f32;
    assert!(
        (0.22..=0.38).contains(&rate),
        "标准强度下约三成的屏有一格试水，实际 {rate}"
    );
}

#[test]
fn a_probe_the_user_opens_brings_the_category_back() {
    let mut profile = veteran();
    profile
        .categories
        .insert("asmr".into(), counter(0.0, 8.0, 40.0));
    assert!(profile.categories["asmr"].marginal());
    // 浏览器在用户打开试水内容时给这个分类记一次喜欢。
    profile.categories.get_mut("asmr").unwrap().liked += 1.0;
    assert!(!profile.categories["asmr"].marginal());
    let share = run(&profile, &catalog(), 30, 200).per_category["asmr"];
    assert!(share > 0.3, "回到普通分配后应当重新出现，实际 {share}");
}

#[test]
fn probes_fall_back_to_hot_items_when_nothing_matches_the_taste() {
    let catalog = catalog();
    let mut profile = veteran();
    profile.tags.clear();
    profile.strength = Strength::Bold;
    profile
        .categories
        .insert("asmr".into(), counter(0.0, 8.0, 40.0));
    let tally = run(&profile, &catalog, 30, 200);
    let ranks: Vec<Option<i32>> = tally
        .pages
        .iter()
        .flat_map(|page| page.picks.iter())
        .filter(|pick| pick.why == Why::Probe)
        .map(|pick| catalog[pick.index].hot_rank)
        .collect();
    assert!(ranks.len() > 60, "大胆强度下试水更勤：{}", ranks.len());
    assert!(
        ranks.iter().all(|rank| matches!(rank, Some(1..=2))),
        "{ranks:?}"
    );
}

#[test]
fn everything_marginal_still_fills_the_page() {
    let catalog = catalog();
    let mut profile = Profile::default();
    for category in CATEGORIES {
        profile
            .categories
            .insert(category.into(), counter(0.0, 10.0, 50.0));
    }
    let page = recommend(&profile, &catalog, 30, false, &mut StdRng::seed_from_u64(3));
    assert_eq!(page.picks.len(), 30);
    assert!(page.explain.marginal.is_empty());
}

#[test]
fn strength_controls_how_much_a_page_varies() {
    let catalog = catalog();
    let spread = |strength| {
        let mut profile = veteran();
        profile.strength = strength;
        let tally = run(&profile, &catalog, 30, 300);
        // 主打以外的分类一共拿到多少格。
        30.0 - tally.per_category["jav"]
    };
    let (conservative, standard, bold) = (
        spread(Strength::Conservative),
        spread(Strength::Standard),
        spread(Strength::Bold),
    );
    assert!(
        conservative < standard && standard < bold,
        "保守 {conservative}，标准 {standard}，大胆 {bold}"
    );
}

#[test]
fn fatigue_moves_the_page_away_from_what_was_just_watched() {
    let catalog = catalog();
    let rested = run(&veteran(), &catalog, 30, 300).per_category["jav"];
    let mut tired = veteran();
    tired.categories.get_mut("jav").unwrap().fatigue = 8.0;
    let tired = run(&tired, &catalog, 30, 300).per_category["jav"];
    assert!(tired < rested - 1.0, "刚看了很多 jav：{rested} → {tired}");
}

#[test]
fn disliked_tags_are_kept_out_and_liked_tags_come_first() {
    let catalog = catalog();
    let mut profile = veteran();
    profile.tags.insert("t3".into(), -5.0);
    let tally = run(&profile, &catalog, 30, 50);
    let mut liked = 0;
    let mut total = 0;
    for pick in tally.pages.iter().flat_map(|page| page.picks.iter()) {
        let tags = &catalog[pick.index].tags;
        assert!(!tags.contains(&"t3".to_owned()), "不想看的标签不该出现");
        if pick.why == Why::Interest {
            total += 1;
            liked += usize::from(tags.contains(&"巨乳".to_owned()));
        }
    }
    // 候选里只有四分之一带这个标签。
    assert!(
        liked * 2 > total,
        "兴趣格子里带喜欢标签的应当过半：{liked}/{total}"
    );
}

#[test]
fn orientation_preference_tilts_the_page() {
    let catalog = catalog();
    let mut profile = veteran();
    profile.orientation = "portrait".into();
    let tally = run(&profile, &catalog, 30, 50);
    let picks: Vec<&Pick> = tally
        .pages
        .iter()
        .flat_map(|page| page.picks.iter())
        .collect();
    let portrait = picks
        .iter()
        .filter(|pick| catalog[pick.index].orientation == "portrait")
        .count();
    assert!(
        portrait as f32 > picks.len() as f32 * 0.6,
        "{portrait}/{}",
        picks.len()
    );
}

#[test]
fn a_chosen_category_fills_the_whole_page() {
    let catalog: Vec<Candidate> = catalog()
        .into_iter()
        .filter(|candidate| candidate.category == "anime")
        .collect();
    let mut profile = veteran();
    // 即使这个分类已经被边缘化，用户点进来就照常给。
    profile
        .categories
        .insert("anime".into(), counter(0.0, 9.0, 50.0));
    let page = recommend(&profile, &catalog, 30, true, &mut StdRng::seed_from_u64(5));
    assert_eq!(page.picks.len(), 30);
    assert_eq!(page.explain.probe + page.explain.explore, 0);
    assert!(page.explain.hot >= 2);
}

#[test]
fn neighbours_differ_when_the_page_allows_it() {
    let catalog = catalog();
    let tally = run(&veteran(), &catalog, 30, 100);
    let mut same = 0;
    let mut pairs = 0;
    for page in &tally.pages {
        for pair in page.picks.windows(2) {
            pairs += 1;
            same += usize::from(catalog[pair[0].index].category == catalog[pair[1].index].category);
        }
    }
    assert!(
        (same as f32) < pairs as f32 * 0.12,
        "相邻同分类 {same}/{pairs}"
    );
}

#[test]
fn small_or_empty_inputs_are_handled() {
    let catalog = catalog();
    let mut rng = StdRng::seed_from_u64(1);
    assert!(recommend(&veteran(), &[], 30, false, &mut rng)
        .picks
        .is_empty());
    assert!(recommend(&veteran(), &catalog, 0, false, &mut rng)
        .picks
        .is_empty());
    let few = &catalog[..7];
    let page = recommend(&veteran(), few, 30, false, &mut rng);
    assert_eq!(page.picks.len(), 7, "候选不够时有多少给多少");
    assert_eq!(
        recommend(&veteran(), &catalog, 1, false, &mut rng)
            .picks
            .len(),
        1
    );
}

#[test]
fn hostile_profiles_are_tamed() {
    let json = serde_json::json!({
        "strength": "bold",
        "categories": {"jav": {"a": 1e30, "b": -5, "f": 1e9, "n": -1}},
        "kinds": {"video": -3.0},
        "tags": {"x": 99.0, "y": -99.0},
        "orientation": "sideways"
    });
    let profile: Profile = serde_json::from_value(json).unwrap();
    let profile = profile.sanitized();
    let jav = profile.categories["jav"];
    assert_eq!(
        (jav.liked, jav.passed, jav.fatigue, jav.shown),
        (1000.0, 0.0, 50.0, 0.0)
    );
    assert_eq!(profile.kinds["video"], 0.0);
    assert_eq!((profile.tags["x"], profile.tags["y"]), (10.0, -10.0));
    assert_eq!(profile.orientation, "");
    let mut many = Profile::default();
    for n in 0..200 {
        many.tags.insert(format!("tag{n}"), n as f32 / 100.0);
    }
    let many = many.sanitized();
    assert_eq!(many.tags.len(), MAX_PROFILE_TAGS);
    assert!(many.tags.contains_key("tag199") && !many.tags.contains_key("tag0"));
    assert_eq!(many.liked_tags(3), ["tag199", "tag198", "tag197"]);
    // 空的请求体也是合法画像。
    let empty: Profile = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, Profile::default());
    assert_eq!(empty.maturity(), 0.0);
}

#[test]
fn quality_combines_source_ranking_and_in_house_popularity() {
    let base = Candidate::default();
    assert_eq!(base.quality(), 0.0);
    let top = Candidate {
        hot_rank: Some(1),
        ..base.clone()
    };
    let lower = Candidate {
        hot_rank: Some(30),
        ..base.clone()
    };
    let stale = Candidate {
        hot_rank: Some(1),
        hot_age_days: 6.0,
        ..base.clone()
    };
    assert!(top.hotness() > lower.hotness() && top.hotness() > stale.hotness());
    assert_eq!(top.hotness(), 1.0);
    let popular = Candidate {
        opens: 200,
        likes: 30,
        ..base.clone()
    };
    assert!(popular.quality() > 0.5 && popular.quality() < 1.0);
    let both = Candidate {
        hot_rank: Some(30),
        opens: 200,
        likes: 30,
        ..base
    };
    assert!(both.quality() > popular.quality() && both.quality() > lower.quality());
}

#[test]
fn skin_and_region_preferences_pull_matching_items_forward() {
    // 同一个分类里，一半作品标了肤色和地域，另一半各标别的。
    let mut catalog: Vec<Candidate> = catalog()
        .into_iter()
        .filter(|candidate| candidate.category == "adult")
        .collect();
    for (index, candidate) in catalog.iter_mut().enumerate() {
        candidate.hot_rank = None;
        // 按三条一组交错，避开和候选里别的属性（方向、新旧）的规律重合。
        candidate.skin = if (index / 3) % 2 == 0 { "tan" } else { "fair" }.to_owned();
        candidate.region = if index % 5 == 0 { "kr" } else { "western" }.to_owned();
    }
    let share = |profile: &Profile, wanted: fn(&Candidate) -> bool| {
        let mut hits = 0;
        let mut total = 0;
        for seed in 0..40 {
            let mut rng = StdRng::seed_from_u64(seed);
            let page = recommend(profile, &catalog, 12, true, &mut rng);
            total += page.picks.len();
            hits += page
                .picks
                .iter()
                .filter(|pick| wanted(&catalog[pick.index]))
                .count();
        }
        hits as f32 / total as f32
    };
    let tan: fn(&Candidate) -> bool = |candidate| candidate.skin == "tan";
    let neutral = veteran();
    let mut fond = veteran();
    fond.skins.insert("tan".into(), counter(25.0, 2.0, 40.0));
    fond.skins.insert("fair".into(), counter(1.0, 12.0, 40.0));
    let (before, after) = (share(&neutral, tan), share(&fond, tan));
    assert!(
        after > before + 0.1,
        "喜欢小麦色之后占比应当明显上升：{before} → {after}"
    );
    // 不是一刀切：另一种肤色仍然会出现。
    assert!(after < 0.95, "{after}");

    // 浏览器给的离谱数字不该把排序带偏。
    let mut broken = veteran();
    broken
        .skins
        .insert("tan".into(), counter(f32::NAN, -5.0, f32::INFINITY));
    let sane = share(&broken.sanitized(), tan);
    assert!((sane - before).abs() < 0.15, "{before} → {sane}");
}

#[test]
fn mixed_pages_balance_kinds_across_categories_and_at_the_front() {
    let pool = catalog();
    let mut keen = Profile::default();
    for item in &pool {
        if item.kind == "video" {
            keen.categories
                .insert(item.category.clone(), counter(45.0, 4.0, 65.0));
        }
    }
    let mut skipped = keen.clone();
    for item in &pool {
        if item.kind != "video" {
            // 只展示过 30 次，未主动屏蔽。
            skipped
                .categories
                .insert(item.category.clone(), counter(0.0, 6.0, 30.0));
        }
    }
    for profile in [Profile::default(), keen, skipped] {
        for size in [8, 30] {
            for seed in 0..32 {
                let page = recommend(
                    &profile,
                    &pool,
                    size,
                    false,
                    &mut StdRng::seed_from_u64(seed),
                );
                let kinds: Vec<_> = page
                    .picks
                    .iter()
                    .map(|pick| pool[pick.index].kind.as_str())
                    .collect();
                assert_eq!(kinds.len(), size);
                for kind in &kinds {
                    assert!(
                        kinds.iter().filter(|k| *k == kind).count() <= size / 2,
                        "seed {seed}: {kinds:?}"
                    );
                }
                assert!(
                    kinds.windows(2).all(|w| w[0] != w[1]),
                    "seed {seed}: {kinds:?}"
                );
            }
        }
    }
}

#[test]
fn a_scarce_kind_does_not_shorten_the_page_or_override_negative_tags() {
    let mut pool = catalog();
    let mut others = 0;
    for item in &mut pool {
        if item.kind != "video" {
            others += 1;
            if others > 2 {
                item.tags = vec!["skip".into()];
            }
        }
    }
    let mut profile = veteran();
    profile.tags.insert("skip".into(), -4.0);
    let page = recommend(&profile, &pool, 8, false, &mut StdRng::seed_from_u64(3));
    assert_eq!(page.picks.len(), 8);
    assert_eq!(
        page.picks
            .iter()
            .filter(|p| pool[p.index].kind != "video")
            .count(),
        2
    );
    assert!(page
        .picks
        .iter()
        .all(|p| !pool[p.index].tags.iter().any(|s| s == "skip")));
}
