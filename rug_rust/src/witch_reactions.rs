//! 50 authentic, punchy Egyptian Arabic sweeping reactions for the interactive witch overlay.

pub const IDLE_REACTIONS: &[&str] = &[
    "لو الديسكتوب اتزحم ناديني بس",
    "واقفالك بالمكنسة وجاهزة للإشارة",
    "الدنيا نضيفة؟ أشك الصراحة!",
    "اضغط عليّا بس وانا أروّقلك الدنيا",
    "السجادة دي شياكة أوي على فكرة",
    "فين الكراكيب؟ حاسة إن في زحمة!",
    "دوس عليّا لو عاوز كنسة سريعة",
    "قاعدة مستنية أي أيقونة تضايقك",
    "لو في حاجة مضايقاك نخبيها تحت!",
    "تمام التمام.. المكنسة سخنانة أهيه",
];

pub const CLICK_WAIT_REACTIONS: &[&str] = &[
    "حاضر بكنسهم أهوه.. حدّد بس!",
    "أمرك يا باشا، علّم عليهم وحالاً!",
    "من عيوني.. اختارهم ودوس عليّا",
    "يلا بينا! حدّد الكراكيب وانا أتصرف",
    "حاضر يا سيدي، جايالك بالمكنسة",
    "ثواني وتبقى فلة.. حدّدهم بس",
    "يا سلام! ده يوم الكنس العالمي",
    "أول ما تحدّدهم قولي وانا ألمّهم!",
];

pub const WALK_TO_ICON_REACTIONS: &[&str] = &[
    "استنى.. جايالك أهوه!",
    "أهو جايالك بالمكنسة، ثواني بس",
    "يا مسهّل.. رايحة ألم الكراكيب",
    "وسّع كده خليني أوصلهم!",
    "ماشية أهوه.. متستعجلش!",
    "كل ده زحمة على الديسكتوب؟",
];

pub const SWEEP_REACTIONS: &[&str] = &[
    "حاضر بكنسهم أهوه.. يا مسهّل!",
    "كش كش.. يلا ناحية السجادة!",
    "شيل دي وحط دي، كله هيتلم!",
    "يا ساتر التراب ده كله جه منين!",
    "اتزحلقي يلا.. محدش شايف!",
    "واحدة واحدة وكله تحت السجادة",
    "الكنسة دي عاوزة كوباية شاي بعدها",
    "يلا قدامي كده من غير عطلة!",
];

pub const LIFT_RUG_REACTIONS: &[&str] = &[
    "حاسب بس أرفعلك طرف السجادة",
    "هوب! رجلي شغالة تمام أهوه",
    "ثانية أفتحلك المخبا السري",
    "استنى السجادة تقيلة شوية!",
];

pub const SWEEP_UNDER_REACTIONS: &[&str] = &[
    "ادخلي تحت السجادة.. ولا من شاف!",
    "كده الديسكتوب هيبقى مراية!",
    "حشرتهم كلهم تحت.. سر في بير!",
    "شغل معلمين والله، كله مستخبي",
    "كمان حتة جوه عشان محدش يلمحهم",
];

pub const COMPLETED_REACTIONS: &[&str] = &[
    "خلصنا يا فندم.. الدنيا بتبرق!",
    "تمام كده، كنستهم وخبيتهم زي الفل",
    "نضافة مية مية.. مش باين حاجة!",
    "أيوة بقى! كنسة تدرّس في الكتب",
    "خلصت خلاص، لو احتجتني دوس عليّا",
];

pub const DRAG_REACTIONS: &[&str] = &[
    "بالراحة عليّا يا باشا هتوقعني!",
    "هتوديني فين؟ المكنسة هتتخبط!",
];

pub const CANCEL_REACTIONS: &[&str] = &[
    "خلاص بطّلت كنس.. زي ما تحب!",
];

pub const DROP_REACTIONS: &[&str] = &[
    "المكان ده لطيف أوي، هاقف هنا",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReactionKind {
    Idle,
    ClickWait,
    WalkToIcon,
    Sweep,
    LiftRug,
    SweepUnder,
    Completed,
    Drag,
    Cancel,
    Drop,
}

impl ReactionKind {
    pub fn pool(self) -> &'static [&'static str] {
        match self {
            ReactionKind::Idle => IDLE_REACTIONS,
            ReactionKind::ClickWait => CLICK_WAIT_REACTIONS,
            ReactionKind::WalkToIcon => WALK_TO_ICON_REACTIONS,
            ReactionKind::Sweep => SWEEP_REACTIONS,
            ReactionKind::LiftRug => LIFT_RUG_REACTIONS,
            ReactionKind::SweepUnder => SWEEP_UNDER_REACTIONS,
            ReactionKind::Completed => COMPLETED_REACTIONS,
            ReactionKind::Drag => DRAG_REACTIONS,
            ReactionKind::Cancel => CANCEL_REACTIONS,
            ReactionKind::Drop => DROP_REACTIONS,
        }
    }
}

pub fn pick_reaction(kind: ReactionKind, cursor: &mut usize) -> &'static str {
    let pool = kind.pool();
    let idx = *cursor % pool.len();
    *cursor = cursor.wrapping_add(1);
    pool[idx]
}

#[allow(dead_code)]
pub fn total_reaction_count() -> usize {
    IDLE_REACTIONS.len()
        + CLICK_WAIT_REACTIONS.len()
        + WALK_TO_ICON_REACTIONS.len()
        + SWEEP_REACTIONS.len()
        + LIFT_RUG_REACTIONS.len()
        + SWEEP_UNDER_REACTIONS.len()
        + COMPLETED_REACTIONS.len()
        + DRAG_REACTIONS.len()
        + CANCEL_REACTIONS.len()
        + DROP_REACTIONS.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn has_exactly_50_unique_egyptian_reactions() {
        assert_eq!(total_reaction_count(), 50);
        let mut seen = HashSet::new();
        for pool in [
            IDLE_REACTIONS,
            CLICK_WAIT_REACTIONS,
            WALK_TO_ICON_REACTIONS,
            SWEEP_REACTIONS,
            LIFT_RUG_REACTIONS,
            SWEEP_UNDER_REACTIONS,
            COMPLETED_REACTIONS,
            DRAG_REACTIONS,
            CANCEL_REACTIONS,
            DROP_REACTIONS,
        ] {
            for &line in pool {
                assert!(seen.insert(line), "Duplicate reaction found: {line}");
            }
        }
        assert_eq!(seen.len(), 50);
    }
}
