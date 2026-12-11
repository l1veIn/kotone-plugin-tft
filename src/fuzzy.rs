//! 跨赛季常青外号表、规范化分词、拼音首字母与编辑距离模糊匹配。
//!
//! 仅内置跨赛季不变的英雄联盟常青英雄外号与云顶常青装备/散件外号，不包含任何具体赛季数据。

/// 英雄联盟跨赛季常青英雄外号 -> 标准中文名 + 常见英文片段。
const EVERGREEN_CHAMPION_ALIASES: &[(&str, &[&str])] = &[
    ("狗头", &["内瑟斯", "nasus"]),
    ("轮子妈", &["希维尔", "sivir"]),
    ("女警", &["凯特琳", "caitlyn"]),
    ("盲僧", &["李青", "leesin"]),
    ("瞎子", &["李青", "leesin"]),
    ("剑圣", &["易", "masteryi"]),
    ("狐狸", &["阿狸", "ahri"]),
    ("发条", &["奥莉安娜", "orianna"]),
    ("酒桶", &["古拉加斯", "gragas"]),
    ("石头人", &["墨菲特", "malphite"]),
    ("机器人", &["布里茨", "blitzcrank"]),
    ("木木", &["阿木木", "amumu"]),
    ("大嘴", &["克格莫", "kogmaw"]),
    ("小炮", &["崔丝塔娜", "tristana"]),
    ("老鼠", &["图奇", "twitch"]),
    ("男枪", &["格雷福斯", "graves"]),
    ("女枪", &["厄运小姐", "missfortune"]),
    ("赏金", &["厄运小姐", "missfortune"]),
    ("猪妹", &["瑟庄妮", "sejuani"]),
    ("风女", &["迦娜", "janna"]),
    ("琴女", &["娑娜", "sona"]),
    ("星妈", &["索拉卡", "soraka"]),
    ("奶妈", &["索拉卡", "soraka"]),
    ("扇子妈", &["卡尔玛", "karma"]),
    ("光辉", &["拉克丝", "lux"]),
    ("火男", &["布兰德", "brand"]),
    ("冰鸟", &["艾尼维亚", "anivia"]),
    ("冰女", &["丽桑卓", "lissandra"]),
    ("卡牌", &["崔斯特", "twistedfate"]),
    ("船长", &["普朗克", "gangplank"]),
    ("鳄鱼", &["雷克顿", "renekton"]),
    ("皇子", &["嘉文四世", "jarvaniv"]),
    ("蛮王", &["泰达米尔", "tryndamere"]),
    ("武器", &["贾克斯", "jax"]),
    ("刀妹", &["艾瑞莉娅", "irelia"]),
    ("青钢影", &["卡蜜尔", "camille"]),
    ("剑姬", &["菲奥娜", "fiora"]),
    ("男刀", &["泰隆", "talon"]),
    ("狮子狗", &["雷恩加尔", "rengar"]),
    ("螳螂", &["卡兹克", "khazix"]),
    ("寡妇", &["伊芙琳", "evelynn"]),
    ("蜘蛛", &["伊莉丝", "elise"]),
    ("豹女", &["奈德丽", "nidalee"]),
    ("人马", &["赫卡里姆", "hecarim"]),
    ("大树", &["茂凯", "maokai"]),
    ("泰坦", &["诺提勒斯", "nautilus"]),
    ("日女", &["蕾欧娜", "leona"]),
    ("滑板鞋", &["卡莉丝塔", "kalista"]),
    ("寒冰", &["艾希", "ashe"]),
    ("ez", &["伊泽瑞尔", "ezreal"]),
    ("vn", &["薇恩", "vayne"]),
    ("金克斯", &["金克丝", "jinx"]),
    ("狼人", &["沃里克", "warwick"]),
    ("炼金", &["辛吉德", "singed"]),
    ("诺手", &["德莱厄斯", "darius"]),
    ("铁男", &["莫德凯撒", "mordekaiser"]),
    ("腕豪", &["瑟提", "sett"]),
    ("剑魔", &["亚托克斯", "aatrox"]),
    ("狗熊", &["沃利贝尔", "volibear"]),
    ("大虫子", &["科加斯", "chogath"]),
    ("蚂蚱", &["玛尔扎哈", "malzahar"]),
    ("乌鸦", &["斯维因", "swain"]),
    ("吸血鬼", &["弗拉基米尔", "vladimir"]),
    ("蛇女", &["卡西奥佩娅", "cassiopeia"]),
    ("死歌", &["卡尔萨斯", "karthus"]),
    ("稻草人", &["费德提克", "fiddlesticks"]),
    ("天使", &["凯尔", "kayle"]),
    ("时光", &["基兰", "zilean"]),
    ("猫咪", &["悠米", "yuumi"]),
    ("锤石", &["锤石", "thresh"]),
    ("泽力", &["泽丽", "zeri"]),
    ("亚索", &["亚索", "yasuo"]),
    ("永恩", &["永恩", "yone"]),
    ("德莱文", &["德莱文", "draven"]),
    ("卢锡安", &["卢锡安", "lucian"]),
    ("赛娜", &["赛娜", "senna"]),
    ("塞拉斯", &["塞拉斯", "sylas"]),
    ("阿卡丽", &["阿卡丽", "akali"]),
    ("卡莎", &["卡莎", "kaisa"]),
    ("格温", &["格温", "gwen"]),
    ("蔚", &["蔚", "vi"]),
];

/// 云顶之弈跨赛季常青基础散件与核心成装外号。
const EVERGREEN_ITEM_ALIASES: &[(&str, &[&str])] = &[
    // 基础散件
    ("大剑", &["暴风大剑", "bfsword"]),
    ("宝剑", &["暴风大剑", "bfsword"]),
    ("弓", &["反曲之弓", "recurvebow"]),
    ("反曲弓", &["反曲之弓", "recurvebow"]),
    ("攻速", &["反曲之弓", "recurvebow"]),
    ("大棒", &["无用大棒", "needlesslylargerod"]),
    ("法强", &["无用大棒", "needlesslylargerod"]),
    ("眼泪", &["女神之泪", "tearofthegoddess"]),
    ("水滴", &["女神之泪", "tearofthegoddess"]),
    ("蓝泪", &["女神之泪", "tearofthegoddess"]),
    ("锁子甲", &["锁子甲", "chainvest"]),
    ("护甲", &["锁子甲", "chainvest"]),
    ("甲", &["锁子甲", "chainvest"]),
    ("斗篷", &["负极斗篷", "negatroncloak"]),
    ("魔抗", &["负极斗篷", "negatroncloak"]),
    ("贝壳", &["负极斗篷", "negatroncloak"]),
    ("腰带", &["巨人腰带", "giantsbelt"]),
    ("血量", &["巨人腰带", "giantsbelt"]),
    ("拳套", &["拳套", "sparringgloves"]),
    ("暴击", &["拳套", "sparringgloves"]),
    ("手套", &["拳套", "sparringgloves"]),
    ("铲子", &["金铲铲", "spatula"]),
    ("金铲", &["金铲铲", "spatula"]),
    ("锅", &["金锅锅", "fryingpan"]),
    ("金锅", &["金锅锅", "fryingpan"]),
    // 常青成装
    ("羊刀", &["鬼索的狂暴之刃", "guinsoosrageblade"]),
    ("青龙刀", &["朔极之矛", "spearofshojin"]),
    ("法爆", &["珠光护手", "jeweledgauntlet"]),
    ("板甲", &["石像鬼石板甲", "gargoylestoneplate"]),
    ("无尽", &["无尽之刃", "infinityedge"]),
    ("轻语", &["最后的轻语", "lastwhisper"]),
    ("巨杀", &["巨人杀手", "giantslayer"]),
    ("饮血", &["汲取剑", "bloodthirster"]),
    ("血手", &["斯特拉克的挑战护手", "steraksgage"]),
    ("泰坦", &["泰坦的坚决", "titansresolve"]),
    ("水银", &["水银", "quicksilver"]),
    ("夜刃", &["夜之锋刃", "edgeofnight"]),
    ("杀人剑", &["死亡之刃", "deathblade"]),
    ("帽子", &["灭世者的死亡之帽", "rabadonsdeathcap"]),
    ("大帽", &["灭世者的死亡之帽", "rabadonsdeathcap"]),
    ("蓝霸符", &["蓝霸符", "bluebuff"]),
    ("蓝buff", &["蓝霸符", "bluebuff"]),
    ("红霸符", &["红霸符", "redbuff"]),
    ("红buff", &["红霸符", "redbuff"]),
    ("大天使", &["大天使之杖", "archangelsstaff"]),
    ("纳什", &["纳什之牙", "nashorstooth"]),
    ("鬼书", &["莫雷洛秘典", "morellonomicon"]),
    ("电刀", &["斯塔缇克电刃", "statikkshiv"]),
    ("离子", &["离子火花", "ionicspark"]),
    ("离子火花", &["离子火花", "ionicspark"]),
    ("科技枪", &["海克斯科技枪刃", "hextechgunblade"]),
    ("头盔", &["适应性头盔", "adaptivehelm"]),
    ("适应性", &["适应性头盔", "adaptivehelm"]),
    ("正义", &["正义之手", "handofjustice"]),
    ("破防", &["破防者", "guardbreaker", "strikersflail"]),
    ("强袭", &["强袭者的链枷", "strikersflail"]),
    ("日炎", &["日炎斗篷", "sunfirecape"]),
    ("反甲", &["棘刺背心", "bramblevest"]),
    ("龙牙", &["巨龙之爪", "dragonsclaw"]),
    ("狂徒", &["狂徒铠甲", "warmogsarmor"]),
    ("心之钢", &["坚定之心", "steadfastheart"]),
    ("薄暮", &["薄暮法袍", "evenshroud"]),
    ("救赎", &["救赎", "redemption", "spiritvisage"]),
    ("绿甲", &["振奋盔甲", "spiritvisage"]),
    ("冰甲", &["圣盾使的誓约", "protectorsvow"]),
    ("冰心", &["圣盾使的誓约", "protectorsvow"]),
    ("冕卫", &["冕卫", "crownguard"]),
    ("窃贼", &["窃贼手套", "thiefsgloves"]),
    ("偷偷", &["窃贼手套", "thiefsgloves"]),
    ("虚空杖", &["虚空之杖", "voidstaff"]),
    ("海妖", &["海妖之怒", "krakensfury"]),
    ("自然之力", &["金铲铲冠冕", "tacticianscrown"]),
];

/// 将查询词规范化：小写并去掉标点、空格、连接符。
pub fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '-' | '_'
                        | '\''
                        | '"'
                        | '·'
                        | '•'
                        | '【'
                        | '】'
                        | '('
                        | ')'
                        | '（'
                        | '）'
                        | '/'
                        | '\\'
                        | '：'
                        | ':'
                        | ','
                        | '，'
                        | '.'
                )
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// 将用户输入的英雄外号展开为一组规范候选词。
pub fn expand_champion_query(query: &str) -> Vec<String> {
    let norm = normalize(query);
    let mut out = vec![norm.clone()];
    for (alias, targets) in EVERGREEN_CHAMPION_ALIASES {
        if normalize(alias) == norm {
            for t in *targets {
                out.push(normalize(t));
            }
        }
    }
    out
}

/// 将用户输入的装备/散件外号展开为一组规范候选词。
pub fn expand_item_query(query: &str) -> Vec<String> {
    let norm = normalize(query);
    let mut out = vec![norm.clone()];
    for (alias, targets) in EVERGREEN_ITEM_ALIASES {
        if normalize(alias) == norm {
            for t in *targets {
                out.push(normalize(t));
            }
        }
    }
    out
}

/// 轻量级 Levenshtein 编辑距离（按 Unicode 字符计数）。
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// 轻量级常见汉字拼音首字母映射（用于如 "yd" -> "羊刀"、"ql" -> "青龙"、"al" -> "阿狸" 这类速打匹配）。
fn zh_initial(c: char) -> Option<char> {
    match c {
        '阿' | '艾' | '安' | '奥' | '暗' => Some('a'),
        '暴' | '冰' | '布' | '波' | '巴' | '卑' | '薄' | '板' | '霸' => Some('b'),
        '崔' | '翠' | '刺' | '重' | '超' | '城' => Some('c'),
        '大' | '德' | '刀' | '斗' | '电' | '盾' | '打' | '第' => Some('d'),
        '厄' | '恶' | '二' => Some('e'),
        '法' | '风' | '菲' | '佛' | '反' | '费' | '弗' => Some('f'),
        '狗' | '光' | '鬼' | '盖' | '格' | '古' | '高' | '冠' | '锅' => Some('g'),
        '狐' | '火' | '皇' | '护' | '寒' | '海' | '赫' | '黑' | '红' | '滑' => Some('h'),
        '剑' | '金' | '巨' | '嘉' | '贾' | '迦' | '基' | '杰' | '爵' | '救' | '棘' | '坚' => {
            Some('j')
        }
        '卡' | '凯' | '克' | '科' | '狂' | '快' | '控' => Some('k'),
        '李' | '丽' | '拉' | '雷' | '露' | '卢' | '蕾' | '蓝' | '龙' | '离' | '炼' | '狼'
        | '轮' | '老' | '狸' => Some('l'),
        '盲' | '墨' | '木' | '茂' | '玛' | '莫' | '梅' | '米' | '魔' | '冕' | '灭' | '蛮' => {
            Some('m')
        }
        '内' | '奈' | '诺' | '纳' | '妮' | '女' | '男' | '奶' | '能' => Some('n'),
        '欧' => Some('o'),
        '普' | '破' | '炮' | '潘' => Some('p'),
        '青' | '琴' | '拳' | '轻' | '窃' | '强' | '千' => Some('q'),
        '日' | '瑞' | '人' | '芮' | '仁' | '荣' => Some('r'),
        '石' | '瑟' | '娑' | '索' | '赛' | '塞' | '斯' | '史' | '朔' | '水' | '锁' | '圣'
        | '杀' | '死' | '蛇' | '狮' | '赏' | '扇' => Some('s'),
        '泰' | '图' | '提' | '天' | '铁' | '螳' | '头' | '偷' => Some('t'),
        '薇' | '维' | '沃' | '蔚' | '无' | '腕' | '乌' | '武' | '纹' => Some('w'),
        '希' | '辛' | '霞' | '小' | '星' | '虚' | '吸' | '血' | '迅' | '心' | '瞎' => {
            Some('x')
        }
        '亚' | '永' | '易' | '伊' | '悠' | '羊' | '眼' | '腰' | '饮' | '夜' | '影' | '岩'
        | '银' | '云' => Some('y'),
        '泽' | '珠' | '正' | '振' | '蜘' | '赵' | '佐' | '战' | '转' | '装' => Some('z'),
        c if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

pub fn pinyin_initials(s: &str) -> String {
    s.chars().filter_map(zh_initial).collect()
}

/// 计算查询词列表与目标候选文本集合的最佳匹配分（0.0–1.0）。
pub fn best_match_score(queries: &[String], targets: &[&str]) -> f64 {
    let mut best = 0.0_f64;
    for q in queries {
        if q.is_empty() {
            continue;
        }
        let q_ascii_only = q.is_ascii() && q.len() >= 2;
        for raw_target in targets {
            let t = normalize(raw_target);
            if t.is_empty() {
                continue;
            }
            if &t == q {
                return 1.0;
            }
            if t.starts_with(q) || q.starts_with(&t) {
                let ratio = (q.chars().count().min(t.chars().count()) as f64)
                    / (q.chars().count().max(t.chars().count()) as f64);
                best = best.max(0.82 + 0.16 * ratio);
                continue;
            }
            if t.contains(q) || q.contains(&t) {
                let ratio = (q.chars().count().min(t.chars().count()) as f64)
                    / (q.chars().count().max(t.chars().count()) as f64);
                best = best.max(0.70 + 0.20 * ratio);
                continue;
            }
            if q_ascii_only {
                let initials = pinyin_initials(raw_target);
                if !initials.is_empty() && (initials == *q || initials.starts_with(q)) {
                    best = best.max(0.76);
                }
            }
            let max_len = q.chars().count().max(t.chars().count());
            if max_len >= 2 {
                let dist = levenshtein(q, &t);
                let sim = 1.0 - (dist as f64 / max_len as f64);
                if sim >= 0.55 {
                    best = best.max(sim * 0.85);
                }
            }
        }
    }
    best
}

/// 从英文 API 名称提取纯英雄核心词（例如 `DA_19_Ahri` / `TFT18_Ahri` / `DA_Ahri19` -> `ahri`）。
pub fn canonical_hero_slug(api_name: &str) -> String {
    let stripped = api_name
        .trim()
        .strip_suffix(".png")
        .unwrap_or(api_name.trim());
    let mut parts: Vec<String> = stripped
        .split(['_', '-', ' '])
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();
    // 去掉前缀 da / tft / tft17 / tft18 / set19 / 纯数字
    while let Some(first) = parts.first() {
        let is_prefix = first == "da"
            || first == "tft"
            || first.starts_with("tft") && first[3..].chars().all(|c| c.is_ascii_digit())
            || first.starts_with("set") && first[3..].chars().all(|c| c.is_ascii_digit())
            || first.chars().all(|c| c.is_ascii_digit());
        if is_prefix && parts.len() > 1 {
            parts.remove(0);
        } else {
            break;
        }
    }
    // 先去掉常见角色后缀（_ap / _ad / _tank / _carry），再去掉结尾赛季数字（例如 gromp18 -> gromp）
    while parts.len() > 1
        && matches!(
            parts.last().map(String::as_str),
            Some("ap" | "ad" | "tank" | "carry")
        )
    {
        parts.pop();
    }
    if let Some(last) = parts.last_mut() {
        let trimmed = last.trim_end_matches(|c: char| c.is_ascii_digit());
        if !trimmed.is_empty() {
            *last = trimmed.to_string();
        }
    }
    parts.join("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_evergreen_aliases() {
        let champ = expand_champion_query("狗头");
        assert!(champ.contains(&"内瑟斯".to_string()));
        assert!(champ.contains(&"nasus".to_string()));

        let item = expand_item_query("羊刀");
        assert!(item.contains(&"鬼索的狂暴之刃".to_string()));

        let comp = expand_item_query("大棒");
        assert!(comp.contains(&"无用大棒".to_string()));
    }

    #[test]
    fn fuzzy_matches_typos_and_pinyin_initials() {
        let q1 = expand_item_query("青龙刀");
        assert!(best_match_score(&q1, &["朔极之矛", "DA_SpearOfShojin"]) >= 0.99);

        let q2 = vec![normalize("高级货款")]; // 一字错别字
        assert!(best_match_score(&q2, &["高级贷款"]) >= 0.6);

        let q3 = vec![normalize("al")];
        assert!(best_match_score(&q3, &["阿狸"]) >= 0.75);
    }

    #[test]
    fn canonicalizes_hero_slugs_across_sets() {
        assert_eq!(canonical_hero_slug("DA_19_Ahri"), "ahri");
        assert_eq!(canonical_hero_slug("DA_Ahri19"), "ahri");
        assert_eq!(canonical_hero_slug("TFT17_Briar"), "briar");
        assert_eq!(canonical_hero_slug("DA_Gromp18_AP"), "gromp");
        assert_eq!(canonical_hero_slug("da_19_ahri.png"), "ahri");
    }
}
