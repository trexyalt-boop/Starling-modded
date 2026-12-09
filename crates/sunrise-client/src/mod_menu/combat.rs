//! Combat targeting, rate limits and the small pieces of state the Corz
//! modules share (W-tap window, hit-select window, trails, jump rings).

use super::feature::FeatureRegistry;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct TargetCandidate {
    pub index: usize,
    pub id: u32,
    pub name: String,
    pub kind: String,
    pub position: [f64; 3],
    pub distance: f32,
    pub health: f32,
    pub max_health: f32,
    pub angle: f32,
}

/// What the Sword PvP Bot is doing this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwordPvpState {
    /// Closing the distance, out of reach.
    #[default]
    Approach,
    /// In reach and charged: trading hits.
    Trade,
    /// The target cannot hit back: stay on it and press.
    Pressure,
    /// Just hit, or spacing: step out and reset.
    Reset,
}

pub struct CombatSystem {
    pub last_attack_time: Instant,
    pub silent_aura_last_attack: Instant,
    pub trigger_bot_last_attack: Instant,
    pub auto_clicker_last: Instant,
    pub current_target: Option<TargetCandidate>,
    pub is_falling: bool,
    /// Falling, off the ground and not in water, ignoring the sprint rule:
    /// what Legit mode watches to know a crit is one sprint release away.
    pub falling_raw: bool,
    pub is_sprinting: bool,
    pub is_on_ground: bool,
    /// The next attack would land as a crit right now (falling, off ground,
    /// no sprint, charged), as `tick_mod_menu` saw it this tick.
    pub is_crit_ready: bool,
    pub attack_cooldown_scale: f32,
    /// When the crit sequence started (sprint released, and in Packet mode a
    /// jump demanded). Attacks wait for the fall while it runs, and sprint
    /// stays released so the server sees a crit.
    pub crit_started: Option<Instant>,
    /// A manual click waiting for its crit: the mob index and whether it is
    /// silent, plus when it was queued (a target that never lands is dropped).
    pub crit_pending: Option<(usize, bool)>,
    pub crit_pending_at: Instant,
    /// W-tap: sprint is released until this instant.
    pub wtap_until: Option<Instant>,
    /// W-tap: sprint should be re-engaged once the release window closes.
    pub wtap_reengage: bool,
    /// Hit select: attacks are held until this instant.
    pub hit_select_until: Option<Instant>,
    /// Last health seen, for Auto Jump Reset.
    pub last_health: f32,
    pub pot_at: Instant,
    pub xp_at: Instant,
    pub pearl_at: Instant,
    /// Last Trident Assist action, for its internal cooldown.
    pub trident_at: Instant,
    /// Last Inventory Cleaner sweep, so one drop is sent at a time.
    pub cleaner_at: Instant,
    /// (slot to restore, when) after a Key Pearl swap.
    pub pearl_restore: Option<(usize, Instant)>,
    pub zoom: bool,
    /// 0..1 eased zoom factor.
    pub zoom_progress: f32,
    /// Recent player positions for the trail.
    pub trails: Vec<[f64; 3]>,
    pub trail_at: Instant,
    /// (position, when) of the last jump rings.
    pub jump_rings: Vec<([f64; 3], Instant)>,
    /// Storage positions collected from the world's block entities.
    pub storage: Vec<(u8, [f64; 3])>,
    pub storage_at: Instant,
    pub last_attack_at: Option<Instant>,
    pub last_ground: bool,
    /// Hotbar slot to return to when Auto Tool finishes a block.
    pub prev_tool_slot: Option<usize>,
    // ---- Sword PvP Bot ----
    /// The bot's locked target: (mob index, entity id), revalidated each tick.
    pub sword_pvp_target: Option<(usize, u32)>,
    /// The bot's own crit sequence: sprint released and a jump asked for.
    pub sword_pvp_crit_started: Option<Instant>,
    /// A crit that never found a fall: hits go out without one until this.
    pub sword_pvp_crit_skip_until: Option<Instant>,
    /// Sprint reset after a bot hit: sprint stays released until this instant.
    pub sword_pvp_sprint_until: Option<Instant>,
    /// W-tap before a bot hit: sprint stays released until this instant.
    pub sword_pvp_wtap_until: Option<Instant>,
    /// A W-tap release is done and the hit must go out next tick.
    pub sword_pvp_wtap_pending: bool,
    /// What the bot is doing this tick.
    pub sword_pvp_state: SwordPvpState,
    /// Ticks left of the target's post-swing window.
    pub sword_pvp_target_swing_ticks: i32,
    /// The target was swinging last tick, for the rising edge.
    pub sword_pvp_target_was_swinging: bool,
    /// Ticks since the target last swung, and its smoothed swing interval.
    pub sword_pvp_enemy_swing_gap: i32,
    pub sword_pvp_enemy_swing_avg: f32,
    /// Throttles the sprint-jump used to close a gap.
    pub sword_pvp_jump_at: Option<Instant>,
    /// Ticks since the bot last attacked, for the stall watchdog.
    pub sword_pvp_since_attack: i32,
    /// Ticks of forced push after a stall.
    pub sword_pvp_push_ticks: i32,
    /// Consecutive attacks that took no health off the target.
    pub sword_pvp_misses: i32,
    /// Reach trimmed by missed hits (server reach/ping).
    pub sword_pvp_reach_bias: f64,
    /// Target health at the last bot attack, and when, for the miss check.
    pub sword_pvp_attack_health: Option<(f32, Instant)>,
    /// The locked target's recent hitbox centres, newest last (Backtrack).
    pub sword_pvp_history: Vec<[f64; 3]>,
    /// The entity the history belongs to; a new target clears it.
    pub sword_pvp_history_id: u32,
    /// Silent Aim: the rotation the server is told, while the camera stays
    /// where the user left it.
    pub silent_look: Option<(f32, f32)>,
    /// The bot is driving movement; used to hand the keys back exactly once.
    pub sword_pvp_active: bool,
    /// Strafe direction: -1 left, 0 none, 1 right.
    pub sword_pvp_strafe: i8,
    /// Ticks left before the strafe direction is re-picked.
    pub sword_pvp_strafe_ticks: i32,
    /// Ticks left of the step-back after a hit (spacing).
    pub sword_pvp_retreat_ticks: i32,
    /// Ticks since the bot was last hurt.
    pub sword_pvp_since_hurt: i32,
    pub sword_pvp_last_health: f32,
    // ---- UHC Bot ----
    /// The UHC action in progress (see `uhc_bot.rs`); 0 is none.
    pub uhc_action: u8,
    /// Ticks the current UHC action has been running or waiting.
    pub uhc_ticks: i32,
    /// The UHC bot's locked target: (mob index, entity id).
    pub uhc_target: Option<(usize, u32)>,
    /// Where a UHC bucket was emptied, for the pick-up.
    pub uhc_place_pos: Option<[i32; 3]>,
    /// Throttles the lava/cobweb trap.
    pub uhc_trap_at: Option<Instant>,
    /// Throttles the arrow-cover block.
    pub uhc_cover_at: Option<Instant>,
    /// Throttles the shield-break axe hit.
    pub uhc_shield_at: Option<Instant>,
    /// Throttles the hotbar/armor upkeep clicks.
    pub uhc_inv_at: Option<Instant>,
    /// An emergency action owns the tick; the Sword PvP Bot yields.
    pub uhc_busy: bool,
    /// The bot is holding the movement keys.
    pub uhc_keys_active: bool,
    /// The bot forced `key.use` down and must release it.
    pub uhc_use_held: bool,
}

impl Default for CombatSystem {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            last_attack_time: now,
            silent_aura_last_attack: now,
            trigger_bot_last_attack: now,
            auto_clicker_last: now,
            current_target: None,
            is_falling: false,
            falling_raw: false,
            is_sprinting: false,
            is_on_ground: true,
            is_crit_ready: false,
            attack_cooldown_scale: 1.0,
            crit_started: None,
            crit_pending: None,
            crit_pending_at: now,
            wtap_until: None,
            wtap_reengage: false,
            hit_select_until: None,
            last_health: 20.0,
            pot_at: now,
            xp_at: now,
            pearl_at: now,
            trident_at: now,
            cleaner_at: now,
            pearl_restore: None,
            zoom: false,
            zoom_progress: 0.0,
            trails: Vec::new(),
            trail_at: now,
            jump_rings: Vec::new(),
            storage: Vec::new(),
            storage_at: now,
            last_attack_at: None,
            last_ground: true,
            prev_tool_slot: None,
            sword_pvp_target: None,
            sword_pvp_crit_started: None,
            sword_pvp_crit_skip_until: None,
            sword_pvp_sprint_until: None,
            sword_pvp_wtap_until: None,
            sword_pvp_wtap_pending: false,
            sword_pvp_state: SwordPvpState::Approach,
            sword_pvp_target_swing_ticks: 0,
            sword_pvp_target_was_swinging: false,
            sword_pvp_enemy_swing_gap: 0,
            sword_pvp_enemy_swing_avg: 0.0,
            sword_pvp_jump_at: None,
            sword_pvp_since_attack: 0,
            sword_pvp_push_ticks: 0,
            sword_pvp_misses: 0,
            sword_pvp_reach_bias: 0.0,
            sword_pvp_attack_health: None,
            sword_pvp_history: Vec::new(),
            sword_pvp_history_id: 0,
            silent_look: None,
            sword_pvp_active: false,
            sword_pvp_strafe: 0,
            sword_pvp_strafe_ticks: 0,
            sword_pvp_retreat_ticks: 0,
            sword_pvp_since_hurt: 100,
            sword_pvp_last_health: 20.0,
            uhc_action: 0,
            uhc_ticks: 0,
            uhc_target: None,
            uhc_place_pos: None,
            uhc_trap_at: None,
            uhc_cover_at: None,
            uhc_shield_at: None,
            uhc_inv_at: None,
            uhc_busy: false,
            uhc_keys_active: false,
            uhc_use_held: false,
        }
    }
}

impl CombatSystem {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates target candidates for a combat feature. `friends` are skipped
    /// by every module, as in CorzClient.
    #[allow(clippy::too_many_arguments)]
    pub fn find_target_for<'a, I>(
        &mut self,
        feature_name: &str,
        registry: &FeatureRegistry,
        player_pos: [f64; 3],
        player_yaw: f32,
        player_pitch: f32,
        mobs_iter: I,
    ) -> Option<TargetCandidate>
    where
        I: Iterator<Item = (usize, u32, &'a str, Option<&'a str>, [f64; 3], f32, f32)>,
    {
        let feat = registry.get_feature(feature_name)?;
        if !feat.enabled {
            return None;
        }

        let max_range = feat.get_float_setting("range").clamp(1.0, 10.0);
        let fov = feat.get_float_setting("fov");
        let priority_mode = feat.get_enum_setting("priority");

        // New-style `targets` enum, or the legacy per-kind toggles.
        let targets = feat.setting("targets").map(|s| s.as_enum());
        let (players, monsters, passives) = match targets {
            Some(0) => (true, false, false),
            Some(1) => (true, true, false),
            Some(2) => (false, true, false),
            _ => (
                feat.get_bool_setting("target_players"),
                feat.get_bool_setting("target_monsters"),
                feat.get_bool_setting("target_passives"),
            ),
        };

        let mut candidates = Vec::new();

        for (index, id, kind_id, custom_name, pos, health, max_health) in mobs_iter {
            if health <= 0.0 {
                continue;
            }

            let dx = (pos[0] - player_pos[0]) as f32;
            let dy = (pos[1] - player_pos[1]) as f32;
            let dz = (pos[2] - player_pos[2]) as f32;
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();

            if dist > max_range {
                continue;
            }

            let is_player = kind_id.ends_with("player");
            let is_passive = is_passive_mob(kind_id);
            let is_hostile = !is_player && !is_passive;

            if is_player && !players {
                continue;
            }
            if is_hostile && !monsters {
                continue;
            }
            if is_passive && !passives {
                continue;
            }

            let display_name = custom_name
                .unwrap_or_else(|| kind_id.trim_start_matches("minecraft:"))
                .to_string();
            if is_player && registry.is_friend(&display_name) {
                continue;
            }

            let angle = calculate_angle_diff(player_yaw, player_pitch, dx, dy, dz);
            if fov > 0.0 && angle > (fov.clamp(1.0, 360.0) * 0.5) {
                continue;
            }

            candidates.push(TargetCandidate {
                index,
                id,
                name: display_name,
                kind: kind_id.to_string(),
                position: pos,
                distance: dist,
                health,
                max_health,
                angle,
            });
        }

        match priority_mode {
            1 => candidates.sort_by(|a, b| {
                a.health
                    .partial_cmp(&b.health)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            2 => candidates.sort_by(|a, b| {
                a.angle
                    .partial_cmp(&b.angle)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            _ => candidates.sort_by(|a, b| {
                a.distance
                    .partial_cmp(&b.distance)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
        }

        let best = candidates.into_iter().next();
        self.current_target = best.clone();
        best
    }

    pub fn find_best_target<'a, I>(
        &mut self,
        registry: &FeatureRegistry,
        player_pos: [f64; 3],
        player_yaw: f32,
        player_pitch: f32,
        mobs_iter: I,
    ) -> Option<TargetCandidate>
    where
        I: Iterator<Item = (usize, u32, &'a str, Option<&'a str>, [f64; 3], f32, f32)>,
    {
        self.find_target_for(
            "combat_test",
            registry,
            player_pos,
            player_yaw,
            player_pitch,
            mobs_iter,
        )
    }

    /// Rate limit for a feature: `aps` and `delay` (ms) combined.
    pub fn should_attack_feature(
        &mut self,
        feature_name: &str,
        registry: &FeatureRegistry,
    ) -> bool {
        let Some(feat) = registry.get_feature(feature_name).filter(|f| f.enabled) else {
            return false;
        };
        let aps = feat.get_float_setting("aps");
        let aps_secs = if aps > 0.0 {
            1.0 / aps.clamp(1.0, 20.0)
        } else {
            0.0
        };
        let delay_secs = feat.get_float_setting("delay").max(0.0) / 1000.0;
        let interval = Duration::from_secs_f32(aps_secs.max(delay_secs));
        let now = Instant::now();
        let last_time = match feature_name {
            "silent_aura" => &mut self.silent_aura_last_attack,
            "trigger_bot" => &mut self.trigger_bot_last_attack,
            _ => &mut self.last_attack_time,
        };
        if now.duration_since(*last_time) >= interval {
            *last_time = now;
            true
        } else {
            false
        }
    }

    pub fn should_attack(&mut self, registry: &FeatureRegistry) -> bool {
        self.should_attack_feature("combat_test", registry)
    }

    /// Auto Clicker's own CPS clock, with optional jitter.
    pub fn should_auto_click(&mut self, registry: &FeatureRegistry) -> bool {
        let Some(feat) = registry.get_feature("auto_clicker").filter(|f| f.enabled) else {
            return false;
        };
        let cps = feat.get_float_setting("cps").clamp(1.0, 20.0);
        let jitter = feat.get_int_setting("jitter").max(0) as f32 / 1000.0;
        let mut interval = 1.0 / cps;
        if jitter > 0.0 {
            // A cheap pseudo-random 0..1 from the clock.
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let n = (nanos % 1000) as f32 / 1000.0;
            interval += (n - 0.5) * jitter;
        }
        let now = Instant::now();
        if now.duration_since(self.auto_clicker_last) >= Duration::from_secs_f32(interval.max(0.02))
        {
            self.auto_clicker_last = now;
            true
        } else {
            false
        }
    }

    /// Hit Select holds attacks while the target's hurt window is open.
    pub fn clicks_held(&self) -> bool {
        self.hit_select_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn note_attack(&mut self, registry: &FeatureRegistry) {
        let now = Instant::now();
        self.last_attack_at = Some(now);
        if let Some(f) = registry.get_feature("hit_select").filter(|f| f.enabled) {
            let ms = f.get_int_setting("delay").clamp(0, 300) as u64 + 380;
            self.hit_select_until = Some(now + Duration::from_millis(ms));
        }
        if let Some(f) = registry.get_feature("w_tap").filter(|f| f.enabled) {
            let only_sprint_hits = f.get_bool_setting("only_sprint_hits");
            if !only_sprint_hits || self.is_sprinting {
                let ticks = f.get_int_setting("hold_ticks").clamp(1, 6) as u64;
                self.wtap_until = Some(now + Duration::from_millis(ticks * 50));
                self.wtap_reengage = true;
            }
        }
    }

    pub fn in_wtap(&self) -> bool {
        self.wtap_until.is_some_and(|t| Instant::now() < t)
    }

    /// A crit sequence is running: sprint must stay released (the server
    /// decides the crit from the last movement it was sent) until the hit.
    pub fn crit_active(&self) -> bool {
        self.crit_started.is_some() || self.sword_pvp_crit_started.is_some()
    }

    /// The Sword PvP Bot's sprint reset or W-tap release is still open.
    pub fn sword_pvp_sprint_hold(&self) -> bool {
        self.sword_pvp_sprint_until
            .is_some_and(|t| Instant::now() < t)
            || self
                .sword_pvp_wtap_until
                .is_some_and(|t| Instant::now() < t)
    }

    /// Movement should not sprint this tick: a W-tap release, a crit
    /// sequence or the Sword PvP Bot's sprint reset is holding it off. Read by
    /// the local player's sprint tick so the release reaches the server
    /// instead of being undone by the keys.
    pub fn sprint_suppressed(&self) -> bool {
        self.in_wtap() || self.crit_active() || self.sword_pvp_sprint_hold()
    }

    /// Records a trail point at most every 60 ms.
    pub fn push_trail(&mut self, pos: [f64; 3], max: usize) {
        let now = Instant::now();
        if now.duration_since(self.trail_at) < Duration::from_millis(60) {
            return;
        }
        self.trail_at = now;
        if self.trails.last().is_none_or(|p| {
            (p[0] - pos[0]).abs() + (p[1] - pos[1]).abs() + (p[2] - pos[2]).abs() > 0.05
        }) {
            self.trails.push(pos);
            let max = max.clamp(4, 64);
            if self.trails.len() > max {
                let drop = self.trails.len() - max;
                self.trails.drain(0..drop);
            }
        }
    }

    pub fn push_jump_ring(&mut self, pos: [f64; 3]) {
        let now = Instant::now();
        self.jump_rings.push((pos, now));
        self.jump_rings
            .retain(|(_, at)| now.duration_since(*at) < Duration::from_millis(1400));
    }
}

/// Helper identifying friendly/passive entities.
fn is_passive_mob(kind: &str) -> bool {
    let k = kind.trim_start_matches("minecraft:");
    matches!(
        k,
        "cow"
            | "pig"
            | "sheep"
            | "chicken"
            | "villager"
            | "horse"
            | "donkey"
            | "mule"
            | "cat"
            | "wolf"
            | "parrot"
            | "rabbit"
            | "bat"
            | "squid"
            | "glow_squid"
            | "dolphin"
            | "turtle"
            | "axolotl"
            | "allay"
            | "frog"
            | "tadpole"
            | "camel"
            | "sniffer"
            | "armadillo"
            | "iron_golem"
            | "snow_golem"
    )
}

fn calculate_angle_diff(yaw: f32, pitch: f32, dx: f32, dy: f32, dz: f32) -> f32 {
    let horiz_dist = (dx * dx + dz * dz).sqrt().max(0.001);
    let target_yaw = (-dx).atan2(dz).to_degrees();
    let target_pitch = (-dy).atan2(horiz_dist).to_degrees();

    let diff_yaw = (yaw - target_yaw).abs().rem_euclid(360.0);
    let yaw_angle = if diff_yaw > 180.0 {
        360.0 - diff_yaw
    } else {
        diff_yaw
    };
    let pitch_angle = (pitch - target_pitch).abs();

    (yaw_angle * yaw_angle + pitch_angle * pitch_angle).sqrt()
}

pub fn wrap_degrees(deg: f32) -> f32 {
    let mut d = (deg + 180.0) % 360.0;
    if d < 0.0 {
        d += 360.0;
    }
    d - 180.0
}

/// The view rotation (yaw, pitch) that looks from `eye` at `target`.
pub fn look_at(eye: [f64; 3], target: [f64; 3]) -> (f32, f32) {
    let dx = (target[0] - eye[0]) as f32;
    let dy = (target[1] - eye[1]) as f32;
    let dz = (target[2] - eye[2]) as f32;
    let horiz = (dx * dx + dz * dz).sqrt().max(0.001);
    (
        wrap_degrees((-dx).atan2(dz).to_degrees()),
        (-dy).atan2(horiz).to_degrees().clamp(-90.0, 90.0),
    )
}
