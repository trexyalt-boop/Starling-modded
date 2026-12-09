//! UHC Bot: the survival half of a UHC duel. It drives the client's own
//! keys, hotbar and use packets, so every action is one a player could take.
//!
//! Each tick, the first ready action wins:
//! 1. On fire: water bucket at the feet, picked back up.
//!    Falling: water-bucket MLG when the landing is in reach.
//! 2. Low health: sprint away, wall off, eat a golden apple.
//! 3. 3.0-4.2 blocks: lava or cobweb at the target's feet.
//! 4. Raised shield in reach: axe sprint hit, then back to the sword.
//! 5. Beyond 8 blocks: charged bow with lead and drop compensation.
//! 6. Otherwise the Sword PvP Bot fights; if it is off, a small melee
//!    fallback does.
//!
//! Alongside all of it, the hotbar keeps the items these actions need and
//! the best armor is equipped.

use crate::game::Game;
use crate::game::Hit;
use crate::game::Screen;
use crate::menu::Input;
use std::time::{Duration, Instant};

const UHC_NONE: u8 = 0;
const UHC_MLG_PICKUP: u8 = 4;
const UHC_GAPPLE: u8 = 5;
const UHC_BOW: u8 = 9;
const UHC_LAVA_RECOVER: u8 = 10;
const UHC_WATER: u8 = 11;
const UHC_ARROW_COVER: u8 = 12;
const UHC_SHIELD_HOLD: u8 = 13;

#[derive(Clone, Copy)]
struct UhcCfg {
    self_extinguish: bool,
    mlg: bool,
    mlg_fall: f64,
    gapple: bool,
    gapple_health: f32,
    gapple_retreat: bool,
    raise_wall: bool,
    traps: usize,
    trap_distance: f64,
    shield_break: bool,
    shield_block: bool,
    bow: bool,
    bow_distance: f64,
    bow_charge: i32,
    auto_armor: bool,
    hotbar: bool,
    fallback_melee: bool,
}

impl Game<'_> {
    /// The UHC bot's tick. Runs before the Sword PvP Bot so an emergency
    /// (fire, a fall, a gapple) owns the tick; it hands movement back the
    /// moment it is done.
    pub(super) fn tick_uhc_bot(&mut self) {
        let enabled = self.mod_menu.registry.is_enabled("uhc_bot");
        let playing =
            self.screen == Screen::Playing && !self.spectator() && self.container.is_none();
        if !enabled || !playing {
            self.uhc_stop();
            return;
        }
        let cfg = self.uhc_cfg();

        let Some((pos, on_ground, fall, vy, fire, health, absorption)) =
            self.player.as_ref().map(|p| {
                (
                    [p.position.x, p.position.y, p.position.z],
                    p.ground.on_ground,
                    p.fall_distance,
                    p.velocity.y,
                    p.fire_ticks,
                    p.health.health(),
                    p.health.absorption(),
                )
            })
        else {
            self.uhc_stop();
            return;
        };
        if health <= 0.0 {
            self.uhc_stop();
            return;
        }

        // A live lava trap is a passive job: it must not own the tick, or the
        // sword stops swinging while the enemy cooks.
        if self.mod_menu.combat.uhc_action == UHC_LAVA_RECOVER {
            let _ = self.uhc_step_lava_recover();
        }

        // A running action keeps the tick until it completes.
        let action = self.mod_menu.combat.uhc_action;
        let busy = match action {
            UHC_MLG_PICKUP => self.uhc_step_mlg_pickup(),
            UHC_GAPPLE => self.uhc_step_gapple(cfg),
            UHC_BOW => self.uhc_step_bow(cfg),
            UHC_WATER => self.uhc_step_water(),
            UHC_ARROW_COVER => self.uhc_step_arrow_cover(),
            UHC_SHIELD_HOLD => self.uhc_step_shield_hold(),
            _ => false,
        };
        let busy = busy
            || (action == UHC_NONE
                && self.uhc_begin(cfg, pos, on_ground, fall, vy, fire, health, absorption));

        self.mod_menu.combat.uhc_busy = busy;
        if !busy {
            self.uhc_release_keys();
            self.uhc_hold_use(false);
            self.uhc_upkeep(cfg, health, absorption);
            if !self.mod_menu.registry.is_enabled("sword_pvp") && cfg.fallback_melee {
                self.uhc_melee();
            }
        }
    }

    fn uhc_cfg(&self) -> UhcCfg {
        let Some(f) = self.mod_menu.registry.get_feature("uhc_bot") else {
            return UhcCfg {
                self_extinguish: true,
                mlg: true,
                mlg_fall: 4.0,
                gapple: true,
                gapple_health: 12.0,
                gapple_retreat: true,
                raise_wall: true,
                traps: 3,
                trap_distance: 4.0,
                shield_break: true,
                shield_block: true,
                bow: true,
                bow_distance: 8.0,
                bow_charge: 20,
                auto_armor: true,
                hotbar: true,
                fallback_melee: true,
            };
        };
        UhcCfg {
            self_extinguish: f.get_bool_setting("self_extinguish"),
            mlg: f.get_bool_setting("mlg"),
            mlg_fall: f64::from(f.get_float_setting("mlg_fall")).clamp(2.0, 20.0),
            gapple: f.get_bool_setting("gapple"),
            gapple_health: f.get_float_setting("gapple_health").clamp(2.0, 20.0),
            gapple_retreat: f.get_bool_setting("gapple_retreat"),
            raise_wall: f.get_bool_setting("raise_wall"),
            traps: f.get_enum_setting("traps"),
            trap_distance: f64::from(f.get_float_setting("trap_distance")).clamp(2.5, 4.2),
            shield_break: f.get_bool_setting("shield_break"),
            shield_block: f.get_bool_setting("shield_block"),
            bow: f.get_bool_setting("bow"),
            bow_distance: f64::from(f.get_float_setting("bow_distance")).clamp(5.0, 32.0),
            bow_charge: f.get_int_setting("bow_charge").clamp(5, 40),
            auto_armor: f.get_bool_setting("auto_armor"),
            hotbar: f.get_bool_setting("hotbar"),
            fallback_melee: f.get_bool_setting("fallback_melee"),
        }
    }

    /// Pick the next action by priority. `true` when it took this tick.
    #[allow(clippy::too_many_arguments)]
    fn uhc_begin(
        &mut self,
        cfg: UhcCfg,
        pos: [f64; 3],
        on_ground: bool,
        fall: f64,
        vy: f64,
        fire: i32,
        health: f32,
        absorption: f32,
    ) -> bool {
        // An item use already in progress (the player's own eating, or a bow
        // release still in flight) owns the hand: changing the slot would
        // cancel it, so wait it out.
        if self.using.is_some() {
            return false;
        }
        // 1a. On fire: water at the feet.
        if cfg.self_extinguish
            && fire > 0
            && !self.uhc_in_water(pos)
            && self.uhc_exact(&["minecraft:water_bucket"]).is_some()
            && self.uhc_ground_below(pos, 2).is_some()
            && self.uhc_start_water(pos)
        {
            return true;
        }
        // 1b. A fall that is about to land: water MLG.
        if cfg.mlg && !on_ground && fall >= cfg.mlg_fall && vy < -0.4 {
            if let Some(ground) = self.uhc_ground_below(pos, 8) {
                let gap = pos[1] - f64::from(ground);
                // The bucket's 4.5-block reach is measured from the eyes, so
                // the ground can only be ~2.9 blocks below the feet.
                if (1.0..=2.9).contains(&gap)
                    && self.uhc_exact(&["minecraft:water_bucket"]).is_some()
                    && self.uhc_start_mlg(pos, ground)
                {
                    return true;
                }
            }
        }
        // 2. Low health: gapple, but only where the enemy cannot punish
        // the eat. The window is the WaveDog one: never eat under an arrow,
        // and never eat inside an enemy's reach unless cover goes up first.
        let target = self.uhc_target(pos);
        if cfg.gapple
            && self.uhc_gapple_slot().is_some()
            && self.uhc_needs_apple(health, absorption, cfg)
        {
            if self.uhc_apple_plan(cfg, target) {
                return true;
            }
        }
        // 3. Caught in a cobweb: water breaks it, otherwise the sword does.
        if self.uhc_touching_web(pos)
            && self.uhc_exact(&["minecraft:water_bucket"]).is_some()
            && self.uhc_start_water(pos)
        {
            return true;
        }
        // 3-5 need a target.
        let Some(index) = target else {
            return false;
        };
        let (t_pos, t_ground, _t_vel, _t_hp) = self.uhc_mob_info(index);
        let dist = {
            let d = [t_pos[0] - pos[0], t_pos[1] - pos[1], t_pos[2] - pos[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        };
        // 3a. An arrow drawn at us from range with no block to hide behind:
        // the off-hand shield. Inside sword reach the shield only loses the
        // trade, so it stays down there.
        if cfg.shield_block
            && dist > 4.5
            && dist <= 20.0
            && self.uhc_opponent_drawing_bow(index)
            && self.uhc_offhand_shield()
            && self.uhc_start_shield_hold(index)
        {
            return true;
        }
        // 3b. An arrow is being drawn at us: a single block on the line is
        // worth more than a trade.
        if dist <= 20.0
            && self.uhc_opponent_drawing_bow(index)
            && self.uhc_has_block()
            && self
                .mod_menu
                .combat
                .uhc_cover_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(350))
        {
            self.mod_menu.combat.uhc_cover_at = Some(Instant::now());
            if self.uhc_cover_line(index, true) {
                self.mod_menu.combat.uhc_action = UHC_ARROW_COVER;
                return true;
            }
        }
        // 4. Lava or cobweb at the feet. Lava only when the target cannot
        // step out of it: grounded, slow, and mid-swing; otherwise the web
        // holds them for the follow-up.
        // The bucket only reaches about 4.5 blocks, so the top of the trap
        // window never goes past 4.8 however the setting is pushed.
        let trap_max = (cfg.trap_distance + 0.8).min(4.8);
        if cfg.traps != 0
            && (3.0..=trap_max).contains(&dist)
            && t_ground
            && self
                .mod_menu
                .combat
                .uhc_trap_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(2000))
        {
            let wanted = cfg.traps;
            let lava = self.uhc_exact(&["minecraft:lava_bucket"]).is_some();
            let web = self.uhc_exact(&["minecraft:cobweb"]).is_some();
            if (wanted == 1 && lava) || (wanted == 2 && web) || (wanted == 3 && (lava || web)) {
                let prefer_lava = match wanted {
                    1 => true,
                    2 => false,
                    _ => lava,
                };
                if self.uhc_trap(index, t_pos, prefer_lava) {
                    return true;
                }
            }
        }
        // 5. A raised shield in reach: break it with an axe.
        if cfg.shield_break
            && dist <= 3.0
            && self
                .mod_menu
                .combat
                .uhc_shield_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(5000))
            && self.uhc_shield_up(index)
            && self.uhc_contains(&["_axe"]).is_some()
            && self.uhc_start_shield(index)
        {
            return true;
        }
        // 6. Ranged: a charged bow with arrows to fire.
        if cfg.bow
            && dist > cfg.bow_distance
            && self.uhc_exact(&["minecraft:bow"]).is_some()
            && self.uhc_has_arrow()
        {
            return self.uhc_start_bow();
        }
        false
    }

    /// `UhcTools.needsApple`: eat below 15 only when the absorption buffer
    /// is gone (or already at 9), plus the module's own threshold.
    fn uhc_needs_apple(&self, health: f32, absorption: f32, cfg: UhcCfg) -> bool {
        health + absorption <= cfg.gapple_health
            || (health <= 15.0 && (health <= 9.0 || absorption <= 1.0))
    }

    /// `UhcTools.appleRecovery`: pick a moment, or make one with cover.
    fn uhc_apple_plan(&mut self, cfg: UhcCfg, target: Option<usize>) -> bool {
        let Some(index) = target else {
            return self.uhc_start_gapple(cfg);
        };
        let Some((_i, t_pos, vel, _h)) = self.uhc_locked_info() else {
            return false;
        };
        let Some(pos) = self
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z])
        else {
            return false;
        };
        let dist = self.uhc_dist(pos, t_pos);
        let closing =
            (vel[0] * (pos[0] - t_pos[0]) + vel[2] * (pos[2] - t_pos[2])) / dist.max(0.001);
        let trapped = self.uhc_touching_web(t_pos);
        let reach = self.uhc_dist(t_pos, pos);
        let projected = reach - closing.max(0.0) * if trapped { 2.0 } else { 6.0 };
        let visible = self.uhc_line_clear(
            [t_pos[0], t_pos[1] + 1.62, t_pos[2]],
            [pos[0], pos[1] + 1.5, pos[2]],
            dist,
        );
        let ranged = self.uhc_opponent_drawing_bow(index);
        let safe = if ranged {
            false
        } else if !visible {
            projected >= 2.35
        } else {
            projected >= if trapped { 3.8 } else { 6.0 }
        };
        if safe {
            return self.uhc_start_gapple(cfg);
        }
        // No clean window: put a block on their line, then eat behind it.
        if self.uhc_has_block() && self.uhc_cover_line(index, true) {
            return self.uhc_start_gapple(cfg);
        }
        // Cornered and nearly dead: eating through one hit beats dying.
        if self
            .player
            .as_ref()
            .is_some_and(|p| p.health.health() <= 6.0)
            && dist > 2.2
        {
            return self.uhc_start_gapple(cfg);
        }
        false
    }

    /// Place one cobblestone where it crosses the opponent's eye-to-us line.
    /// Returns false when nothing legal is in reach.
    fn uhc_cover_line(&mut self, index: usize, prefer_near: bool) -> bool {
        let Some(slot) = self.uhc_exact(&["minecraft:cobblestone"]) else {
            return false;
        };
        let Some(eye) = self.eye_position() else {
            return false;
        };
        let Some(t_eye) = self.mobs.get(index).map(|m| {
            let c = m.bounds().center();
            [c.x, m.position.y + 1.62, c.z]
        }) else {
            return false;
        };
        let mut dx = eye[0] - t_eye[0];
        let mut dy = eye[1] - t_eye[1];
        let mut dz = eye[2] - t_eye[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        if len < 0.5 {
            return false;
        }
        (dx, dy, dz) = (dx / len, dy / len, dz / len);
        self.selected = slot;
        // Sample from our side back towards the shooter so the block lands
        // inside our own reach.
        let reach = 4.3_f64.min(len - 0.4);
        let steps = ((reach * 4.0) as i32).max(1);
        let mut cells = Vec::new();
        for i in 1..=steps {
            let s = reach * f64::from(i) / f64::from(steps);
            let at = [
                (eye[0] + dx * s).floor() as i32,
                (eye[1] + dy * s).floor() as i32,
                (eye[2] + dz * s).floor() as i32,
            ];
            if !cells.contains(&at) {
                cells.push(at);
            }
        }
        if !prefer_near {
            cells.reverse();
        }
        for at in cells {
            if !self.uhc_block_air(at) {
                continue;
            }
            // Never wall ourselves in.
            if self.uhc_self_cell(at) {
                continue;
            }
            if self.uhc_adjacent_named(at, "lava") {
                continue;
            }
            for face in [
                [0, -1, 0],
                [0, 1, 0],
                [1, 0, 0],
                [-1, 0, 0],
                [0, 0, 1],
                [0, 0, -1],
            ] {
                let base = [at[0] + face[0], at[1] + face[1], at[2] + face[2]];
                if !self.uhc_block_solid(base) {
                    continue;
                }
                let opposite = [-face[0], -face[1], -face[2]];
                if self.uhc_place_block(base, opposite) {
                    return true;
                }
            }
        }
        false
    }

    // ------------------------------------------------------- self rescue

    fn uhc_start_mlg(&mut self, pos: [f64; 3], ground: i32) -> bool {
        let Some(slot) = self.uhc_exact(&["minecraft:water_bucket"]) else {
            return false;
        };
        self.uhc_apply_keys(false, false, false, false);
        self.selected = slot;
        // Look at the ground's top face: the bucket places water in the cell
        // above it, where the fall lands.
        self.uhc_aim_point([
            pos[0].floor() + 0.5,
            f64::from(ground) + 1.0,
            pos[2].floor() + 0.5,
        ]);
        let started = matches!(self.use_item(), Ok(Some(_)));
        if started {
            self.mod_menu.combat.uhc_action = UHC_MLG_PICKUP;
            self.mod_menu.combat.uhc_ticks = 20;
            self.mod_menu.combat.uhc_place_pos =
                Some([pos[0].floor() as i32, ground + 1, pos[2].floor() as i32]);
        } else {
            self.mod_menu.combat.uhc_action = UHC_NONE;
        }
        started
    }

    fn uhc_step_mlg_pickup(&mut self) -> bool {
        let mut ticks = self.mod_menu.combat.uhc_ticks;
        ticks -= 1;
        self.mod_menu.combat.uhc_ticks = ticks;
        let on_ground = self.player.as_ref().is_some_and(|p| p.ground.on_ground);
        if !on_ground && ticks > 0 {
            return true;
        }
        self.mod_menu.combat.uhc_action = UHC_NONE;
        let Some(slot) = self.uhc_exact(&["minecraft:bucket"]) else {
            return false;
        };
        self.selected = slot;
        if let Some(point) = self.mod_menu.combat.uhc_place_pos {
            let feet = [
                f64::from(point[0]) + 0.5,
                f64::from(point[1]),
                f64::from(point[2]) + 0.5,
            ];
            self.uhc_aim_point(feet);
        }
        let _ = self.use_item();
        false
    }

    // --------------------------------------------------------- gapple

    fn uhc_gapple_slot(&self) -> Option<usize> {
        self.uhc_exact(&["minecraft:enchanted_golden_apple", "minecraft:golden_apple"])
    }

    fn uhc_start_gapple(&mut self, cfg: UhcCfg) -> bool {
        let Some(slot) = self.uhc_gapple_slot() else {
            return false;
        };
        if self.using.is_some() {
            return false;
        }
        // Wall the line first, while the cobblestone can still be held: a
        // slot change would cancel the gapple's use. A block on the enemy's
        // eye line is worth more than the blind two-high wall.
        if cfg.raise_wall {
            let index = self.mod_menu.combat.uhc_target.map(|(i, _)| i);
            let covered = index.is_some_and(|i| self.uhc_cover_line(i, true));
            if !covered {
                self.uhc_wall_behind();
                self.uhc_wall_behind();
            }
        }
        self.selected = slot;
        self.uhc_hold_use(true);
        let started = matches!(self.use_item(), Ok(Some(_)));
        if !started {
            self.uhc_hold_use(false);
            return false;
        }
        self.mod_menu.combat.uhc_action = UHC_GAPPLE;
        self.mod_menu.combat.uhc_ticks = 0;
        self.uhc_retreat(cfg);
        true
    }

    fn uhc_step_gapple(&mut self, cfg: UhcCfg) -> bool {
        let ticks = self.mod_menu.combat.uhc_ticks + 1;
        self.mod_menu.combat.uhc_ticks = ticks;
        // Still holding right-click keeps the use going.
        self.uhc_hold_use(true);
        if cfg.gapple_retreat {
            self.uhc_retreat(cfg);
        }
        let done = ticks >= 36 || self.using.is_none();
        if done {
            self.uhc_hold_use(false);
            self.mod_menu.combat.uhc_action = UHC_NONE;
            self.uhc_release_keys();
        }
        !done
    }

    /// Sprint away from the target while eating.
    fn uhc_retreat(&mut self, cfg: UhcCfg) {
        // WaveDog `steer` refuses a step into lava or off a ledge. With only
        // four keys, the safe version is to stand and eat rather than back
        // into the hazard.
        let keys = self.uhc_target_keys(true);
        if self.uhc_back_safe() {
            self.uhc_apply_keys(keys.0, keys.1, false, false);
        } else {
            self.uhc_apply_keys(false, false, false, false);
        }
        if cfg.gapple_retreat
            && let Some(p) = self.player.as_mut()
            && !p.mobility_restricted
        {
            let _ = p.set_sprinting(true);
        }
    }

    /// The cell behind the bot is walkable and not lava/fire.
    fn uhc_back_safe(&self) -> bool {
        let Some(p) = self.player.as_ref() else {
            return true;
        };
        let yaw = f64::from(p.yaw);
        // Backward is (sin, -cos) in this client's yaw frame.
        let (dx, dz) = (yaw.to_radians().sin(), -yaw.to_radians().cos());
        let (x, z) = (p.position.x, p.position.z);
        let y = p.position.y.floor() as i32;
        for step in [1.0_f64, 1.8] {
            let at = [
                (x + dx * step).floor() as i32,
                y,
                (z + dz * step).floor() as i32,
            ];
            if self.uhc_named(at, "lava") || self.uhc_named([at[0], at[1] + 1, at[2]], "lava") {
                return false;
            }
            let floor = [at[0], at[1] - 1, at[2]];
            if !self.uhc_block_solid(floor)
                && !self.uhc_named(floor, "water")
                && !self.uhc_block_solid([at[0], at[1] - 2, at[2]])
                && !self.uhc_block_solid([at[0], at[1] - 3, at[2]])
            {
                return false;
            }
        }
        true
    }

    /// Compass keys away from the target: (forward, back) in yaw space.
    fn uhc_target_keys(&self, away: bool) -> (bool, bool) {
        let Some((_i, t_pos, _v, _h)) = self.uhc_locked_info() else {
            return (false, true);
        };
        let Some(pos) = self.player.as_ref().map(|p| [p.position.x, p.position.z]) else {
            return (false, true);
        };
        let (dx, dz) = (t_pos[0] - pos[0], t_pos[2] - pos[1]);
        let yaw = f64::from(self.yaw);
        let (sin, cos) = (yaw.to_radians().sin(), yaw.to_radians().cos());
        // The local forward is (-sin, cos); the target direction is (dx, dz).
        let dot = dx * -sin + dz * cos;
        if away {
            (dot < 0.0, dot >= 0.0)
        } else {
            (dot >= 0.0, dot < 0.0)
        }
    }

    /// One cobblestone between the bot and the target: the feet cell first,
    /// then the head cell against it.
    fn uhc_wall_behind(&mut self) {
        let Some(slot) = self.uhc_exact(&["minecraft:cobblestone"]) else {
            return;
        };
        let Some((_i, t_pos, _v, _h)) = self.uhc_locked_info() else {
            return;
        };
        let Some(pos) = self
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z])
        else {
            return;
        };
        let (dx, dz) = (t_pos[0] - pos[0], t_pos[2] - pos[2]);
        let len = (dx * dx + dz * dz).sqrt().max(0.001);
        let cx = (pos[0] + dx / len).floor() as i32;
        let cz = (pos[2] + dz / len).floor() as i32;
        let feet = pos[1].floor() as i32;
        self.selected = slot;
        let floor_below = [cx, feet - 1, cz];
        if self.uhc_block_solid(floor_below) && self.uhc_block_air([cx, feet, cz]) {
            self.uhc_place_block(floor_below, [0, 1, 0]);
            return;
        }
        let head = [cx, feet + 1, cz];
        if self.uhc_block_solid([cx, feet, cz]) && self.uhc_block_air(head) {
            self.uhc_place_block([cx, feet, cz], [0, 1, 0]);
        }
    }

    // ------------------------------------------------------- lava/cobweb

    /// `UhcTools.trap`: lava only into a target who cannot leave the cell;
    /// a web otherwise, and never when the cell is wet or the enemy is about
    /// to make it wet.
    fn uhc_trap(&mut self, index: usize, t_pos: [f64; 3], prefer_lava: bool) -> bool {
        let (bx, bz) = (t_pos[0].floor() as i32, t_pos[2].floor() as i32);
        let by = t_pos[1].floor() as i32;
        let feet = [bx, by, bz];
        let above = [bx, by + 1, bz];
        let below = [bx, by - 1, bz];
        if !self.uhc_block_air(feet) || !self.uhc_block_solid(below) {
            return false;
        }
        // Never in our own body, and never on a wet cell (water beats lava and
        // wastes the bucket).
        if self.uhc_self_cell(feet) || self.uhc_self_cell(above) {
            return false;
        }
        let wet = self.uhc_named(feet, "water")
            || self.uhc_named(above, "water")
            || self.uhc_adjacent_named(feet, "water");
        let preparing = self.uhc_opponent_preparing_water(index);
        let web_slot = self.uhc_exact(&["minecraft:cobweb"]);
        if wet || preparing {
            // A web on a wet cell still holds them, and water will not wash
            // the web away.
            if let Some(slot) = web_slot {
                self.selected = slot;
                if self.uhc_place_block(below, [0, 1, 0]) {
                    self.mod_menu.combat.uhc_trap_at = Some(Instant::now());
                    return true;
                }
            }
            return false;
        }
        let settled = self.uhc_settled(index);
        if prefer_lava
            && settled
            && !self.uhc_named(feet, "lava")
            && !self.uhc_adjacent_named(feet, "lava")
            && self.uhc_exact(&["minecraft:lava_bucket"]).is_some()
        {
            let Some(slot) = self.uhc_exact(&["minecraft:lava_bucket"]) else {
                return false;
            };
            self.uhc_apply_keys(false, false, false, false);
            self.selected = slot;
            let point = [
                f64::from(bx) + 0.5,
                f64::from(by) - 0.1,
                f64::from(bz) + 0.5,
            ];
            self.uhc_aim_point(point);
            if matches!(self.use_item(), Ok(Some(_))) {
                self.mod_menu.combat.uhc_trap_at = Some(Instant::now());
                self.mod_menu.combat.uhc_action = UHC_LAVA_RECOVER;
                self.mod_menu.combat.uhc_ticks = 0;
                self.mod_menu.combat.uhc_place_pos = Some(feet);
                return true;
            }
        }
        if let Some(slot) = web_slot {
            self.selected = slot;
            if self.uhc_place_block(below, [0, 1, 0]) {
                self.mod_menu.combat.uhc_trap_at = Some(Instant::now());
                return true;
            }
        }
        false
    }

    fn uhc_step_lava_recover(&mut self) -> bool {
        let ticks = self.mod_menu.combat.uhc_ticks + 1;
        self.mod_menu.combat.uhc_ticks = ticks;
        let Some(cell) = self.mod_menu.combat.uhc_place_pos else {
            self.mod_menu.combat.uhc_action = UHC_NONE;
            return false;
        };
        let target_left = self.uhc_locked_info().is_none_or(|(_, t, _, _)| {
            let feet = [
                t[0].floor() as i32,
                t[1].floor() as i32,
                t[2].floor() as i32,
            ];
            let above = [feet[0], feet[1] + 1, feet[2]];
            cell != feet && cell != above
        });
        let caught = self
            .uhc_locked_info()
            .is_some_and(|(i, _, _, _)| self.mobs.get(i).is_some_and(|m| m.fire_ticks > 0));
        let watered = self.uhc_adjacent_named(cell, "water")
            || self
                .uhc_locked_info()
                .is_some_and(|(i, _, _, _)| self.uhc_opponent_preparing_water(i));
        let self_hot = self.player.as_ref().is_some_and(|p| {
            p.fire_ticks > 0 || self.uhc_in_lava([p.position.x, p.position.y, p.position.z])
        });
        let take_back = target_left || (caught && ticks >= 2) || watered || self_hot || ticks >= 14;
        if !take_back {
            // Still a live trap: keep the tick, but play the sword meanwhile.
            return true;
        }
        self.mod_menu.combat.uhc_action = UHC_NONE;
        let Some(slot) = self.uhc_exact(&["minecraft:bucket"]) else {
            return false;
        };
        self.selected = slot;
        self.uhc_aim_point([
            f64::from(cell[0]) + 0.5,
            f64::from(cell[1]) + 0.2,
            f64::from(cell[2]) + 0.5,
        ]);
        let _ = self.use_item();
        false
    }

    /// Water at the feet: douse, or break the web we stand in.
    fn uhc_start_water(&mut self, pos: [f64; 3]) -> bool {
        let Some(slot) = self.uhc_exact(&["minecraft:water_bucket"]) else {
            return false;
        };
        self.uhc_apply_keys(false, false, false, false);
        self.selected = slot;
        let bx = pos[0].floor() as i32;
        let bz = pos[2].floor() as i32;
        let by = pos[1].floor() as i32;
        let point = if self.uhc_block_solid([bx, by - 1, bz]) {
            [f64::from(bx) + 0.5, f64::from(by), f64::from(bz) + 0.5]
        } else {
            [pos[0], pos[1] - 0.4, pos[2]]
        };
        self.uhc_aim_point(point);
        if matches!(self.use_item(), Ok(Some(_))) {
            self.mod_menu.combat.uhc_action = UHC_WATER;
            self.mod_menu.combat.uhc_ticks = 0;
            self.mod_menu.combat.uhc_place_pos = Some([bx, by, bz]);
            return true;
        }
        false
    }

    fn uhc_step_water(&mut self) -> bool {
        let ticks = self.mod_menu.combat.uhc_ticks + 1;
        self.mod_menu.combat.uhc_ticks = ticks;
        let pos = self.player.as_ref().map(|p| {
            [
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            ]
        });
        let fire = self.player.as_ref().is_some_and(|p| p.fire_ticks > 0);
        let web = pos.is_some_and(|p| {
            self.uhc_touching_web([f64::from(p[0]), f64::from(p[1]), f64::from(p[2])])
        });
        // Hold while the fire burns; a source taken back too early only
        // re-ignites. If it is still burning after two seconds, leave the
        // water where it is and fight on.
        if fire && ticks < 40 {
            return true;
        }
        if web && ticks < 6 {
            return true;
        }
        self.mod_menu.combat.uhc_action = UHC_NONE;
        if fire {
            return false;
        }
        // Standing in our own source is fine: the bucket takes the fluid
        // back by ray, and leaving it behind only wastes the bucket.
        let Some(slot) = self.uhc_exact(&["minecraft:bucket"]) else {
            return false;
        };
        self.selected = slot;
        if let Some(p) = self.mod_menu.combat.uhc_place_pos {
            self.uhc_aim_point([
                f64::from(p[0]) + 0.5,
                f64::from(p[1]) + 0.2,
                f64::from(p[2]) + 0.5,
            ]);
        }
        let _ = self.use_item();
        false
    }

    fn uhc_step_arrow_cover(&mut self) -> bool {
        // The block went up on the start tick; give the hand back at once.
        self.mod_menu.combat.uhc_action = UHC_NONE;
        false
    }

    // ------------------------------------------------------- shield break

    fn uhc_start_shield(&mut self, index: usize) -> bool {
        let Some(slot) = self.uhc_contains(&["_axe"]) else {
            return false;
        };
        self.selected = slot;
        self.mod_menu.combat.uhc_shield_at = Some(Instant::now());
        if let Some(p) = self.player.as_mut()
            && !p.mobility_restricted
        {
            let _ = p.set_sprinting(true);
        }
        self.uhc_apply_keys(true, false, false, false);
        self.uhc_face_mob(index);
        if self.remote.is_some() {
            self.remote_attack_mob(index, false);
        } else {
            self.attack_mob(index);
            self.swing_arm();
        }
        // Back to the sword next tick; the axe hit has already gone out.
        if let Some(sword) = self.uhc_contains(&["sword"]) {
            self.selected = sword;
        }
        self.mod_menu.combat.uhc_action = UHC_NONE;
        true
    }

    fn uhc_offhand_shield(&self) -> bool {
        self.offhand
            .as_ref()
            .is_some_and(|s| (&*s.item).contains("shield"))
    }

    /// `defend`: face the shooter and raise the off-hand shield. The shield
    /// only covers the front, so looking at them is part of raising it.
    fn uhc_start_shield_hold(&mut self, index: usize) -> bool {
        if !self.uhc_offhand_shield() {
            return false;
        }
        let Some(m) = self.mobs.get(index) else {
            return false;
        };
        let c = m.bounds().center();
        self.uhc_apply_keys(false, false, false, false);
        self.uhc_aim_point([c.x, c.y + 0.5, c.z]);
        self.uhc_hold_use(true);
        if !matches!(self.use_item(), Ok(Some(_))) {
            self.uhc_hold_use(false);
            return false;
        }
        self.mod_menu.combat.uhc_action = UHC_SHIELD_HOLD;
        self.mod_menu.combat.uhc_ticks = 0;
        true
    }

    fn uhc_step_shield_hold(&mut self) -> bool {
        let ticks = self.mod_menu.combat.uhc_ticks + 1;
        self.mod_menu.combat.uhc_ticks = ticks;
        let Some(index) = self.mod_menu.combat.uhc_target.map(|(i, _)| i) else {
            self.uhc_hold_use(false);
            self.mod_menu.combat.uhc_action = UHC_NONE;
            return true;
        };
        let drawn = self.uhc_opponent_drawing_bow(index);
        if ticks >= 18 || !drawn {
            self.uhc_hold_use(false);
            self.mod_menu.combat.uhc_action = UHC_NONE;
            return true;
        }
        if let Some(m) = self.mobs.get(index) {
            let c = m.bounds().center();
            self.uhc_aim_point([c.x, c.y + 0.5, c.z]);
        }
        self.uhc_hold_use(true);
        true
    }

    fn uhc_shield_up(&self, index: usize) -> bool {
        let Some(m) = self.mobs.get(index) else {
            return false;
        };
        let raised = m.extra.using_item > 0;
        let off = m.extra.off_hand_id() == Some("minecraft:shield");
        let main = m.extra.main_hand_id() == Some("minecraft:shield");
        (off || main) && raised
    }

    // ------------------------------------------------------------- bow

    fn uhc_start_bow(&mut self) -> bool {
        let Some(slot) = self.uhc_exact(&["minecraft:bow"]) else {
            return false;
        };
        if self.using.is_some() {
            return false;
        }
        self.uhc_apply_keys(false, false, false, false);
        self.selected = slot;
        self.uhc_hold_use(true);
        let started = matches!(self.use_item(), Ok(Some(_)));
        if !started {
            self.uhc_hold_use(false);
            return false;
        }
        self.mod_menu.combat.uhc_action = UHC_BOW;
        self.mod_menu.combat.uhc_ticks = 0;
        true
    }

    fn uhc_step_bow(&mut self, cfg: UhcCfg) -> bool {
        let ticks = self.mod_menu.combat.uhc_ticks + 1;
        self.mod_menu.combat.uhc_ticks = ticks;
        // Keep the aim on the lead point every tick of the charge.
        if let Some(index) = self.mod_menu.combat.uhc_target.map(|(i, _)| i) {
            self.uhc_aim_bow(index);
        }
        let lost = self.mod_menu.combat.uhc_target.is_none();
        if ticks >= cfg.bow_charge || lost {
            // Release: the client's use tick fires the arrow on the next step.
            self.uhc_hold_use(false);
            self.mod_menu.combat.uhc_action = UHC_NONE;
            return true;
        }
        self.uhc_hold_use(true);
        true
    }

    /// Aim with the arrow's travel time and gravity: the target's lead point,
    /// lifted by the drop over that time.
    fn uhc_aim_bow(&mut self, index: usize) {
        let Some(eye) = self.eye_position() else {
            return;
        };
        let Some(m) = self.mobs.get(index) else {
            return;
        };
        let (tp, vel) = (
            [m.position.x, m.position.y + 1.2, m.position.z],
            [m.velocity.x, m.velocity.y, m.velocity.z],
        );
        let dist =
            ((tp[0] - eye[0]).powi(2) + (tp[1] - eye[1]).powi(2) + (tp[2] - eye[2]).powi(2)).sqrt();
        // A fully charged arrow leaves at 3 blocks a tick.
        let t = dist / 3.0;
        let drop = 0.5 * 0.05 * t * t;
        let aim = [
            tp[0] + vel[0] * t,
            tp[1] + vel[1] * t + drop,
            tp[2] + vel[2] * t,
        ];
        self.uhc_aim_point(aim);
    }

    // ----------------------------------------------------- hotbar/armor

    fn uhc_upkeep(&mut self, cfg: UhcCfg, _health: f32, _absorption: f32) {
        if !cfg.hotbar && !cfg.auto_armor {
            return;
        }
        // A container click would cancel an item use in progress.
        if self.using.is_some() {
            return;
        }
        if self
            .mod_menu
            .combat
            .uhc_inv_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(400))
        {
            return;
        }
        self.mod_menu.combat.uhc_inv_at = Some(Instant::now());
        if cfg.auto_armor && self.uhc_armor_step() {
            return;
        }
        if cfg.hotbar {
            self.uhc_hotbar_step();
        }
    }

    /// Equip one better armor piece. One click per step: the worn piece is
    /// moved out first, then the better one is quick-moved in.
    fn uhc_armor_step(&mut self) -> bool {
        const PIECES: [&str; 4] = ["helmet", "chestplate", "leggings", "boots"];
        for (kind, piece) in PIECES.iter().enumerate() {
            // `self.armor` is head, chest, legs, feet.
            let worn = self.armor[kind]
                .as_ref()
                .map_or(0, |s| Self::uhc_armor_score(&s.item));
            // Best candidate in the hotbar or main inventory.
            let mut best: Option<(usize, u32)> = None;
            for slot in 0..36 {
                let Some(stack) = self.inventory.get(slot).and_then(|s| s.as_ref()) else {
                    continue;
                };
                if !stack.item.ends_with(*piece) && !(kind == 0 && stack.item.ends_with("cap")) {
                    continue;
                }
                let score = Self::uhc_armor_score(&stack.item);
                if score > worn && best.is_none_or(|(_, b)| score > b) {
                    best = Some((slot, score));
                }
            }
            let Some((candidate, _)) = best else {
                continue;
            };
            // The armor slot's internal index in the player menu: 500 head
            // through 503 feet.
            let armor_internal = 500 + kind;
            if self.armor[kind].is_some() {
                if self.slot_click(armor_internal, 0, Input::QuickMove) {
                    return true;
                }
            } else if self.slot_click(candidate, 0, Input::QuickMove) {
                return true;
            }
        }
        false
    }

    fn uhc_armor_score(id: &str) -> u32 {
        let material = if id.contains("netherite") {
            7
        } else if id.contains("diamond") {
            6
        } else if id.contains("iron") {
            4
        } else if id.contains("chain") {
            3
        } else if id.contains("golden") || id.contains("turtle") {
            2
        } else if id.contains("leather") {
            1
        } else {
            0
        };
        material
    }

    /// One item the hotbar needs, moved up from the main inventory.
    fn uhc_hotbar_step(&mut self) {
        let wanted: [&[&str]; 8] = [
            &["sword"],
            &["minecraft:water_bucket"],
            &["minecraft:lava_bucket"],
            &["minecraft:enchanted_golden_apple", "minecraft:golden_apple"],
            &["minecraft:cobblestone"],
            &["minecraft:cobweb"],
            &["minecraft:bow"],
            &["_axe"],
        ];
        let free = (0..9).any(|s| self.inventory.get(s).is_none_or(|i| i.is_none()));
        if !free {
            return;
        }
        for group in wanted {
            if self.uhc_contains(group).is_some() {
                continue;
            }
            let Some(slot) = (9..36).find(|&s| {
                self.inventory
                    .get(s)
                    .and_then(|i| i.as_ref())
                    .is_some_and(|st| group.iter().any(|id| (&*st.item).contains(*id)))
            }) else {
                continue;
            };
            if self.slot_click(slot, 0, Input::QuickMove) {
                return;
            }
        }
    }

    // -------------------------------------------------------- melee

    fn uhc_melee(&mut self) {
        let Some(pos) = self
            .player
            .as_ref()
            .map(|p| [p.position.x, p.position.y, p.position.z])
        else {
            return;
        };
        let Some(index) = self.uhc_target(pos) else {
            return;
        };
        if !self.held().is_some_and(|s| (&*s.item).contains("sword"))
            && let Some(slot) = self.uhc_contains(&["sword"])
        {
            self.selected = slot;
        }
        self.uhc_face_mob(index);
        let Some(m) = self.mobs.get(index) else {
            return;
        };
        let c = m.bounds().center();
        let t_pos = [c.x, c.y, c.z];
        let dist =
            ((c.x - pos[0]).powi(2) + (c.y - pos[1]).powi(2) + (c.z - pos[2]).powi(2)).sqrt();
        if dist > 2.6 {
            self.uhc_apply_keys(true, false, false, false);
        }
        // Corz `tryAttackTarget`: distance is not enough, the eye ray must
        // reach the body, or every wall hit is a wasted swing.
        let clear = self.eye_position().is_some_and(|eye| {
            self.uhc_line_clear(eye, [t_pos[0], t_pos[1] + 1.2, t_pos[2]], dist)
        });
        if dist <= 2.9 && clear && self.mod_attack_strength_scale() > 0.9 {
            if self.remote.is_some() {
                self.remote_attack_mob(index, false);
            } else {
                self.attack_mob(index);
                self.swing_arm();
            }
            self.mod_menu.combat.note_attack(&self.mod_menu.registry);
        }
    }

    // ------------------------------------------------------- helpers

    fn uhc_exact(&self, ids: &[&str]) -> Option<usize> {
        (0..9).find(|&slot| {
            self.inventory
                .get(slot)
                .and_then(|s| s.as_ref())
                .is_some_and(|st| ids.iter().any(|id| *id == &*st.item))
        })
    }

    /// Any arrow in the inventory: plain, tipped or spectral.
    fn uhc_has_arrow(&self) -> bool {
        self.inventory
            .iter()
            .flatten()
            .any(|s| (&*s.item).contains("arrow"))
    }

    fn uhc_contains(&self, needles: &[&str]) -> Option<usize> {
        (0..9).find(|&slot| {
            self.inventory
                .get(slot)
                .and_then(|s| s.as_ref())
                .is_some_and(|st| needles.iter().any(|id| (&*st.item).contains(*id)))
        })
    }

    fn uhc_ground_below(&self, pos: [f64; 3], reach: i32) -> Option<i32> {
        let x = pos[0].floor() as i32;
        let z = pos[2].floor() as i32;
        let y = pos[1].floor() as i32;
        (1..=reach)
            .find(|&d| self.uhc_block_solid([x, y - d, z]))
            .map(|d| y - d)
    }

    fn uhc_in_water(&self, pos: [f64; 3]) -> bool {
        let at = [
            pos[0].floor() as i32,
            (pos[1] + 0.1).floor() as i32,
            pos[2].floor() as i32,
        ];
        let state = self.world.block(at[0], at[1], at[2]);
        let name = &*self.res.core.facts.get(state).name;
        name.contains("water")
    }

    fn uhc_block_air(&self, at: [i32; 3]) -> bool {
        let state = self.world.block(at[0], at[1], at[2]);
        self.res.core.facts.is_air(state)
    }

    fn uhc_block_solid(&self, at: [i32; 3]) -> bool {
        !self.uhc_block_air(at)
    }

    fn uhc_named(&self, at: [i32; 3], needle: &str) -> bool {
        let state = self.world.block(at[0], at[1], at[2]);
        self.res.core.facts.get(state).name.contains(needle)
    }

    fn uhc_adjacent_named(&self, at: [i32; 3], needle: &str) -> bool {
        [
            [0, -1, 0],
            [0, 1, 0],
            [1, 0, 0],
            [-1, 0, 0],
            [0, 0, 1],
            [0, 0, -1],
        ]
        .iter()
        .any(|f| self.uhc_named([at[0] + f[0], at[1] + f[1], at[2] + f[2]], needle))
    }

    fn uhc_in_lava(&self, pos: [f64; 3]) -> bool {
        let feet = [
            pos[0].floor() as i32,
            (pos[1] + 0.1).floor() as i32,
            pos[2].floor() as i32,
        ];
        self.uhc_named(feet, "lava")
    }

    fn uhc_touching_web(&self, pos: [f64; 3]) -> bool {
        let x = pos[0].floor() as i32;
        let z = pos[2].floor() as i32;
        let y = pos[1].floor() as i32;
        self.uhc_named([x, y, z], "cobweb") || self.uhc_named([x, y + 1, z], "cobweb")
    }

    /// Is `cell` part of the player's own box (feet to head)?
    fn uhc_self_cell(&self, cell: [i32; 3]) -> bool {
        let Some(p) = self.player.as_ref() else {
            return false;
        };
        let (x, y, z) = (p.position.x, p.position.y, p.position.z);
        let min = [x - 0.3, y, z - 0.3];
        let max = [x + 0.3, y + 1.8, z + 0.3];
        f64::from(cell[0]) < max[0]
            && f64::from(cell[0] + 1) > min[0]
            && f64::from(cell[1]) < max[1]
            && f64::from(cell[1] + 1) > min[1]
            && f64::from(cell[2]) < max[2]
            && f64::from(cell[2] + 1) > min[2]
    }

    fn uhc_opponent_preparing_water(&self, index: usize) -> bool {
        self.mobs.get(index).is_some_and(|m| {
            m.extra.main_hand_id() == Some("minecraft:water_bucket")
                || m.extra.off_hand_id() == Some("minecraft:water_bucket")
                || m.extra.main_hand_id() == Some("minecraft:bucket")
                || m.extra.off_hand_id() == Some("minecraft:bucket")
        })
    }

    fn uhc_opponent_drawing_bow(&self, index: usize) -> bool {
        self.mobs.get(index).is_some_and(|m| {
            m.extra.using_item > 0
                && (m.extra.main_hand_id() == Some("minecraft:bow")
                    || m.extra.off_hand_id() == Some("minecraft:bow")
                    || m.extra.main_hand_id() == Some("minecraft:crossbow")
                    || m.extra.off_hand_id() == Some("minecraft:crossbow"))
        })
    }

    fn uhc_settled(&self, index: usize) -> bool {
        self.mobs.get(index).is_some_and(|m| {
            m.ground.on_ground
                && m.velocity.x * m.velocity.x + m.velocity.z * m.velocity.z <= 0.0169
        })
    }

    fn uhc_has_block(&self) -> bool {
        self.uhc_exact(&["minecraft:cobblestone"]).is_some()
    }

    /// `BlockEntityUtils.canVectorMultiply`: nothing solid between two points.
    fn uhc_line_clear(&self, from: [f64; 3], to: [f64; 3], dist: f64) -> bool {
        let (dx, dy, dz) = (to[0] - from[0], to[1] - from[1], to[2] - from[2]);
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        if len < 0.01 {
            return true;
        }
        let dir = [dx / len, dy / len, dz / len];
        let reach = dist.min(len);
        self.clip_ray(from, dir, reach).is_none()
    }

    /// Place the held block against `pos`'s `face`; the block lands beside it.
    fn uhc_place_block(&mut self, pos: [i32; 3], face: [i32; 3]) -> bool {
        let point = [
            f64::from(pos[0]) + 0.5 + f64::from(face[0]) * 0.5,
            f64::from(pos[1]) + 0.5 + f64::from(face[1]) * 0.5,
            f64::from(pos[2]) + 0.5 + f64::from(face[2]) * 0.5,
        ];
        let Some(eye) = self.eye_position() else {
            return false;
        };
        let reach =
            (point[0] - eye[0]).powi(2) + (point[1] - eye[1]).powi(2) + (point[2] - eye[2]).powi(2);
        if reach > 4.5 * 4.5 {
            return false;
        }
        self.uhc_aim_point(point);
        let hit = Hit {
            pos,
            face,
            point,
            inside: false,
        };
        matches!(self.use_hand(Some(&hit)), Ok(true))
    }

    /// Look at `point` and mark the client's pick ray, so item uses (buckets,
    /// a bow) act exactly where the bot looked.
    fn uhc_aim_point(&mut self, point: [f64; 3]) {
        let Some(eye) = self.eye_position() else {
            return;
        };
        let (yaw, pitch) = crate::mod_menu::combat::look_at(eye, point);
        self.uhc_look(yaw, pitch);
    }

    fn uhc_look(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch;
        // The emergency owns the aim; a silent rotation left by the Sword
        // PvP Bot would be sent instead of it.
        self.mod_menu.combat.silent_look = None;
        if let Some(p) = self.player.as_mut() {
            p.yaw = yaw;
            p.pitch = pitch;
        }
        if let Some(eye) = self.eye_position() {
            let dir = crate::game::view_vector(yaw, pitch);
            self.client_pick.ray = Some((eye, dir));
        }
        self.tick_hit.set(None);
    }

    fn uhc_face_mob(&mut self, index: usize) {
        let Some(m) = self.mobs.get(index) else {
            return;
        };
        let c = m.bounds().center();
        self.uhc_aim_point([c.x, c.y, c.z]);
    }

    /// The locked target, re-acquired by distance. The acquisition range is
    /// the bow range when the bow is on, so distant targets can be pressured,
    /// and never less than the melee range setting.
    fn uhc_target(&mut self, pos: [f64; 3]) -> Option<usize> {
        let cfg = self.uhc_cfg();
        let setting = self
            .mod_menu
            .registry
            .get_feature("uhc_bot")
            .map_or(6.0, |f| {
                f64::from(f.get_float_setting("range")).clamp(1.0, 10.0)
            });
        let wide = if cfg.bow {
            cfg.bow_distance.max(setting)
        } else {
            setting
        };
        if let Some((index, id)) = self.mod_menu.combat.uhc_target {
            if let Some(m) = self.mobs.get(index)
                && m.id == id
                && !m.removed
                && m.health > 0.0
                && self.uhc_dist([m.position.x, m.position.y, m.position.z], pos) <= wide
            {
                return Some(index);
            }
            self.mod_menu.combat.uhc_target = None;
        }
        let mode = self
            .mod_menu
            .registry
            .get_feature("uhc_bot")
            .map_or(0, |f| f.get_enum_setting("targets"));
        let mut best: Option<(usize, f64)> = None;
        for (index, m) in self.mobs.iter().enumerate() {
            if m.removed || m.health <= 0.0 {
                continue;
            }
            let is_player = m.kind.id.ends_with("player");
            let take = match mode {
                0 => is_player,
                2 => !is_player,
                _ => true,
            };
            if !take {
                continue;
            }
            let name = m
                .custom_name
                .clone()
                .unwrap_or_else(|| m.kind.id.trim_start_matches("minecraft:").to_string());
            if is_player && self.mod_menu.registry.is_friend(&name) {
                continue;
            }
            let d = self.uhc_dist([m.position.x, m.position.y, m.position.z], pos);
            if d > wide || best.is_some_and(|(_, bd)| d >= bd) {
                continue;
            }
            best = Some((index, d));
        }
        let found = best.map(|(i, _)| (i, self.mobs[i].id));
        self.mod_menu.combat.uhc_target = found;
        found.map(|(i, _)| i)
    }

    fn uhc_dist(&self, a: [f64; 3], b: [f64; 3]) -> f64 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    fn uhc_locked_info(&self) -> Option<(usize, [f64; 3], [f64; 3], f32)> {
        let (index, _) = self.mod_menu.combat.uhc_target?;
        let (pos, _ground, vel, health) = self.uhc_mob_info(index);
        Some((index, pos, vel, health))
    }

    fn uhc_mob_info(&self, index: usize) -> ([f64; 3], bool, [f64; 3], f32) {
        let Some(m) = self.mobs.get(index) else {
            return ([0.0; 3], false, [0.0; 3], 0.0);
        };
        (
            [m.position.x, m.position.y, m.position.z],
            m.ground.on_ground,
            [m.velocity.x, m.velocity.y, m.velocity.z],
            m.health,
        )
    }

    fn uhc_apply_keys(&mut self, forward: bool, back: bool, left: bool, right: bool) {
        use winit::keyboard::KeyCode;
        for (key, down) in [
            (KeyCode::KeyW, forward),
            (KeyCode::KeyS, back),
            (KeyCode::KeyA, left),
            (KeyCode::KeyD, right),
        ] {
            self.keys.override_down(key, down);
        }
        self.mod_menu.combat.uhc_keys_active = true;
    }

    /// Hold or release `key.use`, remembering that the bot forced it so a
    /// later stop only releases what the bot itself pressed.
    fn uhc_hold_use(&mut self, down: bool) {
        if down {
            self.mod_menu.combat.uhc_use_held = true;
        } else if !self.mod_menu.combat.uhc_use_held {
            return;
        } else {
            self.mod_menu.combat.uhc_use_held = false;
        }
        self.set_mapping_held("key.use", down);
    }

    /// Hand the movement keys back unless the Sword PvP Bot is driving them.
    fn uhc_release_keys(&mut self) {
        if !self.mod_menu.combat.uhc_keys_active {
            return;
        }
        self.mod_menu.combat.uhc_keys_active = false;
        if self.mod_menu.combat.sword_pvp_active {
            return;
        }
        use winit::keyboard::KeyCode;
        for key in [KeyCode::KeyW, KeyCode::KeyS, KeyCode::KeyA, KeyCode::KeyD] {
            self.keys.resume_device_input(&key);
        }
    }

    pub(super) fn uhc_stop(&mut self) {
        self.uhc_release_keys();
        self.uhc_hold_use(false);
        let combat = &mut self.mod_menu.combat;
        combat.uhc_busy = false;
        combat.uhc_action = UHC_NONE;
        combat.uhc_ticks = 0;
        combat.uhc_target = None;
        combat.uhc_place_pos = None;
    }
}
