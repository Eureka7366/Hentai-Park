//! 推荐：方案 B（自适应）。
//!
//! 画像存在用户的浏览器里，每次请求带上来；后台不记任何人的口味，推荐是一次无状态的计算。
//! 这个模块是纯函数：给定画像、候选和随机数，排出这一屏。取候选和拼装结果在接口层。
//!
//! 一屏的格子分四种：
//!
//! * **兴趣**：按“长期兴趣 × 最近看腻了没有”分给各个分类，再在分类里按标签、质量、新鲜度挑。
//! * **热门**：源站热门榜上的内容，在分类和站点之间轮着取。画像还没攒够时占大头，
//!   攒够以后只留一小部分。
//! * **尝鲜**：给展示得最少的分类。
//! * **试水**：用户一直不点的分类会被边缘化，不再占普通格子；偶尔拿出一格，
//!   放这个分类里最贴近用户兴趣标签的一条，看口味有没有变。

mod sample;

use std::collections::{BTreeMap, HashMap, HashSet};

use rand::Rng;
use serde::{Deserialize, Serialize};

pub use sample::{beta, normal};

/// 喜欢过这么多次以后，画像算攒够了：热门让位给兴趣。
pub const MATURE_AT: f32 = 20.0;
/// 一个分类至少展示过这么多次，才可能被判为边缘化。
pub const MARGINAL_MIN_SHOWN: f32 = 30.0;
/// 展示够多、兴趣的估计值又低于这个数的分类被边缘化。
pub const MARGINAL_MEAN: f32 = 0.15;
/// 画像攒够以后仍然留给热门的份额。
pub const HOT_FLOOR: f32 = 0.08;
/// 全新用户的热门份额。
pub const HOT_COLD: f32 = 0.8;
/// 不指定分类时，一屏里同一个分类最多占的比例。
pub const CATEGORY_CAP: f32 = 0.5;
/// 标签权重之和低于这个数的内容不推荐：用户明确表示过不想看。
pub const DISLIKE_CUTOFF: f32 = -2.0;
/// 画像里最多带多少个标签。
pub const MAX_PROFILE_TAGS: usize = 64;

/// 推荐强度：变化幅度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Conservative,
    #[default]
    Standard,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// 兴趣的指数：越大越专一。
    pub gamma: f32,
    /// 看腻的力度。
    pub kappa: f32,
    /// 尝鲜格子占非热门格子的比例。
    pub explore: f32,
    /// 打分时加的随机量。
    pub noise: f32,
    /// 每 20 格里出现一格试水的概率。
    pub probe_chance: f32,
}

impl Strength {
    pub const fn tuning(self) -> Tuning {
        match self {
            Self::Conservative => Tuning {
                gamma: 2.0,
                kappa: 0.15,
                explore: 0.06,
                noise: 0.05,
                probe_chance: 0.15,
            },
            Self::Standard => Tuning {
                gamma: 1.3,
                kappa: 0.35,
                explore: 0.12,
                noise: 0.10,
                probe_chance: 0.30,
            },
            Self::Bold => Tuning {
                gamma: 0.8,
                kappa: 0.6,
                explore: 0.22,
                noise: 0.18,
                probe_chance: 0.50,
            },
        }
    }
}

/// 一个分类或地域的账：喜欢、没兴趣、看腻值、展示次数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Counter {
    /// 喜欢了几次（打开、看完、收藏）。
    #[serde(default, rename = "a")]
    pub liked: f32,
    /// 没兴趣几次：明确点了“不感兴趣”，或展示了没点（每次只算一小份）。
    #[serde(default, rename = "b")]
    pub passed: f32,
    /// 看腻值：每看一条加 1，每 20 分钟减半。由浏览器在发请求前衰减好。
    #[serde(default, rename = "f")]
    pub fatigue: f32,
    /// 展示过多少次。
    #[serde(default, rename = "n")]
    pub shown: f32,
}

impl Counter {
    /// 兴趣的估计值。
    pub fn mean(&self) -> f32 {
        (self.liked + 1.0) / (self.liked + self.passed + 2.0)
    }

    pub fn marginal(&self) -> bool {
        self.shown >= MARGINAL_MIN_SHOWN && self.mean() < MARGINAL_MEAN
    }

    fn sanitized(self) -> Self {
        let clamp = |value: f32, max: f32| {
            if value.is_finite() {
                value.clamp(0.0, max)
            } else {
                0.0
            }
        };
        Self {
            liked: clamp(self.liked, 1000.0),
            passed: clamp(self.passed, 1000.0),
            fatigue: clamp(self.fatigue, 50.0),
            shown: clamp(self.shown, 1_000_000.0),
        }
    }
}

/// 浏览器带上来的兴趣画像。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub strength: Strength,
    #[serde(default)]
    pub categories: BTreeMap<String, Counter>,
    #[serde(default)]
    pub regions: BTreeMap<String, Counter>,
    /// 肤色，和地域一样计数。
    #[serde(default)]
    pub skins: BTreeMap<String, Counter>,
    /// 各种形态（video、comic、voice、novel）的看腻值。
    #[serde(default)]
    pub kinds: BTreeMap<String, f32>,
    /// 标签的权重，有正有负。
    #[serde(default)]
    pub tags: BTreeMap<String, f32>,
    /// 偏好的画面方向：`portrait`、`landscape`，或不限。
    #[serde(default)]
    pub orientation: String,
}

impl Profile {
    /// 把浏览器给的数收进合理范围：非数、负数、过大的值都不让它影响计算。
    pub fn sanitized(mut self) -> Self {
        for counter in self
            .categories
            .values_mut()
            .chain(self.regions.values_mut())
            .chain(self.skins.values_mut())
        {
            *counter = counter.sanitized();
        }
        for fatigue in self.kinds.values_mut() {
            *fatigue = if fatigue.is_finite() {
                fatigue.clamp(0.0, 50.0)
            } else {
                0.0
            };
        }
        self.tags.retain(|_, weight| weight.is_finite());
        if self.tags.len() > MAX_PROFILE_TAGS {
            let mut weights: Vec<(String, f32)> =
                std::mem::take(&mut self.tags).into_iter().collect();
            weights.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()).then_with(|| a.0.cmp(&b.0)));
            weights.truncate(MAX_PROFILE_TAGS);
            self.tags = weights.into_iter().collect();
        }
        for weight in self.tags.values_mut() {
            *weight = weight.clamp(-10.0, 10.0);
        }
        if !matches!(self.orientation.as_str(), "portrait" | "landscape") {
            self.orientation.clear();
        }
        self
    }

    /// 画像攒了多少：0 是全新用户，1 是攒够了。
    pub fn maturity(&self) -> f32 {
        let liked: f32 = self.categories.values().map(|counter| counter.liked).sum();
        (liked / MATURE_AT).clamp(0.0, 1.0)
    }

    /// 权重为正的标签，从高到低。取候选时用它们找贴近兴趣的内容。
    pub fn liked_tags(&self, max: usize) -> Vec<String> {
        let mut tags: Vec<(&String, f32)> = self
            .tags
            .iter()
            .filter(|(_, weight)| **weight > 0.0)
            .map(|(tag, weight)| (tag, *weight))
            .collect();
        tags.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        tags.into_iter()
            .take(max)
            .map(|(tag, _)| tag.clone())
            .collect()
    }

    fn category(&self, key: &str) -> Counter {
        self.categories.get(key).copied().unwrap_or_default()
    }

    fn tag_affinity(&self, tags: &[String]) -> f32 {
        tags.iter()
            .filter_map(|tag| self.tags.get(tag))
            .sum::<f32>()
    }
}

/// 一条候选内容里，推荐要看的部分。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub id: i64,
    pub category: String,
    pub kind: String,
    pub source: String,
    pub tags: Vec<String>,
    pub region: String,
    pub skin: String,
    pub orientation: String,
    /// 源站热门榜上的名次（1 起）。
    pub hot_rank: Option<i32>,
    /// 最近一次在榜距今几天。
    pub hot_age_days: f32,
    pub opens: i64,
    pub likes: i64,
    /// 入库距今几天。
    pub age_days: f32,
}

impl Candidate {
    /// 热门程度，0 到 1：名次越靠前越高，离上次在榜越久越低。
    pub fn hotness(&self) -> f32 {
        match self.hot_rank {
            Some(rank) => {
                let by_rank = 1.0 / (1.0 + (rank.max(1) - 1) as f32 / 8.0);
                by_rank * 0.5f32.powf(self.hot_age_days.max(0.0) / 3.0)
            }
            None => 0.0,
        }
    }

    /// 质量，0 到 1：源站的热门程度和站内的打开、喜欢次数，取其强者并叠加。
    pub fn quality(&self) -> f32 {
        let weight = (self.opens.max(0) + 3 * self.likes.max(0)) as f32;
        let popularity = ((1.0 + weight).ln() / 1001f32.ln()).min(1.0);
        1.0 - (1.0 - self.hotness()) * (1.0 - popularity)
    }
}

/// 一格为什么放这条。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    Interest,
    Hot,
    Explore,
    Probe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    /// 候选在传入序列里的位置。
    pub index: usize,
    pub why: Why,
}

/// 这一屏是怎么排出来的，给前端的“系统眼里的你”和测试看。
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Explain {
    pub maturity: f32,
    /// 这一屏的主打分类。画像没攒够时没有主打。
    pub main: Option<String>,
    /// 被边缘化的分类。
    pub marginal: Vec<String>,
    pub interest: usize,
    pub hot: usize,
    pub explore: usize,
    pub probe: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub picks: Vec<Pick>,
    pub explain: Explain,
}

/// 排一屏。`fixed_category` 表示用户选定了一个分类：候选都来自它，不做分类层面的分配。
pub fn recommend(
    profile: &Profile,
    candidates: &[Candidate],
    limit: usize,
    fixed_category: bool,
    rng: &mut impl Rng,
) -> Page {
    let tuning = profile.strength.tuning();
    let maturity = profile.maturity();
    let mut explain = Explain {
        maturity,
        ..Explain::default()
    };
    if limit == 0 || candidates.is_empty() {
        return Page {
            picks: Vec::new(),
            explain,
        };
    }

    // 用户明确不想看的不进任何一种格子。
    let affinity: Vec<f32> = candidates
        .iter()
        .map(|candidate| profile.tag_affinity(&candidate.tags))
        .collect();
    let usable: Vec<usize> = (0..candidates.len())
        .filter(|&index| affinity[index] > DISLIKE_CUTOFF)
        .collect();

    // 每条候选的兴趣分，带一点随机。
    let scores: Vec<f32> = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            interest_score(profile, &tuning, maturity, candidate, affinity[index])
                + tuning.noise * normal(rng)
        })
        .collect();

    let mut by_category: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for &index in &usable {
        by_category
            .entry(candidates[index].category.as_str())
            .or_default()
            .push(index);
    }
    for pool in by_category.values_mut() {
        pool.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    }

    let marginal: Vec<&str> = if fixed_category {
        Vec::new()
    } else {
        by_category
            .keys()
            .copied()
            .filter(|category| profile.category(category).marginal())
            .collect()
    };
    let mut active: Vec<&str> = by_category
        .keys()
        .copied()
        .filter(|category| !marginal.contains(category))
        .collect();
    // 全都被边缘化时不能交白卷：当作都没被边缘化。
    let marginal = if active.is_empty() {
        active = by_category.keys().copied().collect();
        Vec::new()
    } else {
        marginal
    };
    explain.marginal = marginal
        .iter()
        .map(|category| category.to_string())
        .collect();

    let mut chosen = Chosen::new(candidates, &usable, limit, fixed_category);

    // —— 试水：边缘化的分类里，最贴近用户兴趣标签的一条。 ——
    if !marginal.is_empty() {
        let chance = tuning.probe_chance * (limit as f32 / 20.0).min(1.0);
        if rng.random::<f32>() < chance {
            let has_likes = profile.tags.values().any(|weight| *weight > 0.0);
            let best = marginal
                .iter()
                .flat_map(|category| by_category[category].iter().copied())
                .map(|index| {
                    let near = affinity[index].max(0.0);
                    // 有贴近兴趣的就只看贴近程度；都不贴近时退回到最热门的。
                    let key = if has_likes && near > 0.0 {
                        10.0 + near + 0.1 * candidates[index].quality()
                    } else {
                        candidates[index].quality()
                    };
                    (index, key + 0.05 * rng.random::<f32>())
                })
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((index, _)) = best {
                chosen.take(index, Why::Probe, true);
            }
        }
    }

    // —— 热门：在分类之间轮着取，分类里在站点之间轮着取。 ——
    let hot_share = HOT_FLOOR + (HOT_COLD - HOT_FLOOR) * (1.0 - maturity);
    let hot_slots = ((limit as f32 * hot_share).round() as usize).min(limit - chosen.len());
    {
        let mut order = active.clone();
        shuffle(&mut order, rng);
        let mut taken = 0;
        let mut exhausted: HashSet<&str> = HashSet::new();
        while taken < hot_slots && exhausted.len() < order.len() {
            for category in &order {
                if taken >= hot_slots {
                    break;
                }
                if exhausted.contains(category) {
                    continue;
                }
                let best = by_category[category]
                    .iter()
                    .copied()
                    .filter(|&index| chosen.free(index) && candidates[index].hot_rank.is_some())
                    .map(|index| {
                        let from_source = chosen.taken_from(&candidates[index].source) as f32;
                        // 同一个站已经取过的，往后让：等于每个站的榜各取一点。
                        let key = candidates[index].hotness() / (1.0 + from_source)
                            + 0.15 * affinity[index].max(0.0).tanh();
                        (index, key)
                    })
                    .max_by(|a, b| a.1.total_cmp(&b.1));
                match best {
                    Some((index, _)) if chosen.take(index, Why::Hot, false) => taken += 1,
                    _ => {
                        exhausted.insert(category);
                    }
                }
            }
        }
    }

    // —— 尝鲜：展示得最少的分类。 ——
    if !fixed_category && active.len() > 1 {
        let remaining = limit - chosen.len();
        let slots = (remaining as f32 * tuning.explore * maturity.max(0.25)).round() as usize;
        let mut least: Vec<&str> = active.clone();
        least.sort_by(|a, b| {
            profile
                .category(a)
                .shown
                .total_cmp(&profile.category(b).shown)
                .then(a.cmp(b))
        });
        for category in least.iter().cycle().take(slots) {
            if let Some(index) = chosen.best_free(&by_category[category]) {
                chosen.take(index, Why::Explore, false);
            }
        }
    }

    // —— 兴趣：长期兴趣 × 最近看腻了没有。 ——
    let weights: Vec<(&str, f32)> = active
        .iter()
        .map(|category| {
            let counter = profile.category(category);
            let theta = beta(rng, counter.liked + 1.0, counter.passed + 1.0);
            // 证据少的时候不把权重拉尖。
            let theta = maturity * theta + (1.0 - maturity) * 0.5;
            let weight = theta.powf(tuning.gamma) / (1.0 + tuning.kappa * counter.fatigue);
            (*category, weight.max(1e-6))
        })
        .collect();
    let remaining = limit - chosen.len();
    if fixed_category {
        for _ in 0..remaining {
            let Some(index) = active
                .first()
                .and_then(|category| chosen.best_free(&by_category[category]))
            else {
                break;
            };
            chosen.take(index, Why::Interest, false);
        }
    } else {
        // 综合页只为主打细分类保留一格，其余名额按兴趣权重分配，避免挤掉同类型的其他偏好。
        if maturity >= 0.5 {
            if let Some((main, _)) = weights
                .iter()
                .copied()
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(a.0)))
            {
                explain.main = Some(main.to_owned());
                let reserved = if chosen.kind_slots.len() > 1 {
                    remaining.min(1)
                } else {
                    remaining.div_ceil(3)
                };
                for _ in 0..reserved {
                    match chosen.best_free(&by_category[main]) {
                        Some(index) if chosen.take(index, Why::Interest, false) => {}
                        _ => break,
                    }
                }
            }
        }
        let mut open: Vec<(&str, f32)> = weights.clone();
        while chosen.len() < limit && !open.is_empty() {
            let total: f32 = open.iter().map(|(_, weight)| weight).sum();
            let mut point = rng.random::<f32>() * total;
            let mut position = open.len() - 1;
            for (index, (_, weight)) in open.iter().enumerate() {
                if point < *weight {
                    position = index;
                    break;
                }
                point -= weight;
            }
            let category = open[position].0;
            let took = chosen
                .best_free(&by_category[category])
                .is_some_and(|index| chosen.take(index, Why::Interest, false));
            if !took {
                open.remove(position);
            }
        }
    }

    // 补位时放宽细分类上限，仍遵守媒体类型上限。连续略过可能让其他
    // 类型都被降权，综合页先用普通候选，仍有空位再从降权分类里探索。
    // 用户明确屏蔽的分类和标签已在召回或构建 usable 时排除。
    if chosen.len() < limit {
        let mut rest: Vec<_> = usable
            .iter()
            .copied()
            .filter(|&i| chosen.free(i))
            .filter_map(|i| {
                let demoted = marginal.contains(&candidates[i].category.as_str());
                (!demoted || chosen.kind_slots.len() > 1).then_some((demoted, i))
            })
            .collect();
        rest.sort_by(|&(ma, a), &(mb, b)| {
            ma.cmp(&mb)
                .then_with(|| scores[b].total_cmp(&scores[a]))
                .then(a.cmp(&b))
        });
        for (demoted, index) in rest {
            if chosen.len() >= limit {
                break;
            }
            chosen.take(
                index,
                if demoted { Why::Explore } else { Why::Interest },
                true,
            );
        }
    }

    for pick in &chosen.picks {
        match pick.why {
            Why::Interest => explain.interest += 1,
            Why::Hot => explain.hot += 1,
            Why::Explore => explain.explore += 1,
            Why::Probe => explain.probe += 1,
        }
    }
    Page {
        picks: arrange(chosen.picks, candidates),
        explain,
    }
}

/// 一条候选的兴趣分。
fn interest_score(
    profile: &Profile,
    tuning: &Tuning,
    maturity: f32,
    candidate: &Candidate,
    affinity: f32,
) -> f32 {
    let tags = (affinity / 3.0).tanh();
    let fresh = 0.5f32.powf(candidate.age_days.max(0.0) / 14.0);
    let orientation = match (profile.orientation.as_str(), candidate.orientation.as_str()) {
        ("", _) | (_, "") => 0.0,
        (wanted, actual) if wanted == actual => 1.0,
        (_, "square") => 0.0,
        _ => -0.6,
    };
    // 地域和肤色同一种算法：点得多的加分，刚看了很多的暂时降一点。
    let facet = |table: &BTreeMap<String, Counter>, value: &str| match table.get(value) {
        Some(counter) if !value.is_empty() => {
            (counter.mean() - 0.5) - 0.15 * tuning.kappa * counter.fatigue.min(6.0)
        }
        _ => 0.0,
    };
    let region = facet(&profile.regions, &candidate.region);
    let skin = facet(&profile.skins, &candidate.skin);
    let kind_fatigue = profile.kinds.get(&candidate.kind).copied().unwrap_or(0.0);
    // 画像越少，越看质量（热门榜和站内热度），越不看标签。
    (0.5 + 0.5 * maturity) * 0.9 * tags
        + (0.8 - 0.3 * maturity) * candidate.quality()
        + 0.2 * fresh
        + 0.25 * orientation
        + 0.6 * region
        + 0.45 * skin
        - 0.08 * tuning.kappa * kind_fatigue.min(6.0)
}

/// 已经选中的格子，和选的时候要守的上限。
struct Chosen<'a> {
    candidates: &'a [Candidate],
    picks: Vec<Pick>,
    used: HashSet<usize>,
    ids: HashSet<i64>,
    kind_slots: HashMap<&'a str, usize>,
    per_category: HashMap<&'a str, usize>,
    per_source: HashMap<&'a str, usize>,
    limit: usize,
    category_cap: usize,
}

impl<'a> Chosen<'a> {
    fn new(
        candidates: &'a [Candidate],
        usable: &[usize],
        limit: usize,
        fixed_category: bool,
    ) -> Self {
        // 视频等形态可以横跨多个细分类，必须共用名额。按实际可选数量
        // 预留其他类型的空间：其他类型不足半屏时，允许主类型填满余下位置。
        let mut kind_slots = HashMap::new();
        for &index in usable {
            *kind_slots
                .entry(candidates[index].kind.as_str())
                .or_insert(0usize) += 1;
        }
        let target = limit.min(usable.len());
        for count in kind_slots.values_mut() {
            let others = usable.len() - *count;
            *count = if fixed_category {
                limit
            } else {
                target.div_ceil(2).max(target.saturating_sub(others))
            };
        }
        let category_cap = if fixed_category {
            limit
        } else {
            ((limit as f32 * CATEGORY_CAP).ceil() as usize).max(1)
        };
        Self {
            candidates,
            picks: Vec::with_capacity(limit),
            used: HashSet::new(),
            ids: HashSet::new(),
            kind_slots,
            per_category: HashMap::new(),
            per_source: HashMap::new(),
            limit,
            category_cap,
        }
    }

    fn len(&self) -> usize {
        self.picks.len()
    }

    fn free(&self, index: usize) -> bool {
        let candidate = &self.candidates[index];
        self.kind_slots[candidate.kind.as_str()] > 0
            && !self.used.contains(&index)
            && !self.ids.contains(&candidate.id)
    }

    fn taken_from(&self, source: &str) -> usize {
        self.per_source.get(source).copied().unwrap_or(0)
    }

    /// 一个分类里（已按分数排好）第一条还能用的。
    fn best_free(&self, pool: &[usize]) -> Option<usize> {
        pool.iter().copied().find(|&index| self.free(index))
    }

    /// 选中一条。超过分类上限时不选（`force` 用于补位和试水）。
    fn take(&mut self, index: usize, why: Why, force: bool) -> bool {
        let candidate = &self.candidates[index];
        if self.picks.len() >= self.limit || !self.free(index) {
            return false;
        }
        let in_category = self
            .per_category
            .get(candidate.category.as_str())
            .copied()
            .unwrap_or(0);
        if !force && in_category >= self.category_cap {
            return false;
        }
        self.used.insert(index);
        self.ids.insert(candidate.id);
        *self.kind_slots.get_mut(candidate.kind.as_str()).unwrap() -= 1;
        *self
            .per_category
            .entry(candidate.category.as_str())
            .or_default() += 1;
        *self
            .per_source
            .entry(candidate.source.as_str())
            .or_default() += 1;
        self.picks.push(Pick { index, why });
        true
    }
}

/// 排版：热门、尝鲜和试水均匀地插在兴趣格子之间，再打散同类型的内容。
fn arrange(picks: Vec<Pick>, candidates: &[Candidate]) -> Vec<Pick> {
    let (base, special): (Vec<Pick>, Vec<Pick>) = picks
        .into_iter()
        .partition(|pick| pick.why == Why::Interest);
    if base.is_empty() {
        return spread(special, candidates);
    } else if !special.is_empty() {
        let total = base.len() + special.len();
        let step = total as f32 / special.len() as f32;
        let mut slots: Vec<Option<Pick>> = vec![None; total];
        for (n, pick) in special.into_iter().enumerate() {
            // step ≥ 1，所以各自的位置不会撞。
            let position = (((n as f32 + 0.5) * step) as usize).min(total - 1);
            slots[position] = Some(pick);
        }
        let mut base = base.into_iter();
        base = slots
            .into_iter()
            .filter_map(|slot| slot.or_else(|| base.next()))
            .collect::<Vec<_>>()
            .into_iter();
        return spread(base.collect(), candidates);
    }
    spread(base, candidates)
}

/// 优先交错媒体类型；同一种类型内沿用原来的细分类打散规则。
fn spread(mut remaining: Vec<Pick>, candidates: &[Candidate]) -> Vec<Pick> {
    let kind = |pick: &Pick| candidates[pick.index].kind.as_str();
    let mut counts = HashMap::new();
    for pick in &remaining {
        *counts.entry(kind(pick)).or_insert(0usize) += 1;
    }
    let mut out: Vec<Pick> = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let previous = out.last().map(kind);
        // 某类型占剩余条目过半时，这一格必须优先给它，否则末尾会连成一串。
        let urgent = counts
            .iter()
            .find_map(|(&k, &n)| (n > remaining.len() / 2 && Some(k) != previous).then_some(k));
        let position = remaining
            .iter()
            .position(|pick| Some(kind(pick)) != previous && urgent.is_none_or(|k| kind(pick) == k))
            .or_else(|| {
                let previous = out.last()?;
                remaining.iter().take(6).position(|pick| {
                    candidates[pick.index].category != candidates[previous.index].category
                })
            })
            .unwrap_or(0);
        let pick = remaining.remove(position);
        *counts.get_mut(kind(&pick)).unwrap() -= 1;
        out.push(pick);
    }
    out
}

fn shuffle<T>(items: &mut [T], rng: &mut impl Rng) {
    for index in (1..items.len()).rev() {
        items.swap(index, rng.random_range(0..=index));
    }
}

#[cfg(test)]
mod tests;
