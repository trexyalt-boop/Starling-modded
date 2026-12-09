//! The Corz modules' gameplay logic, kept out of `game.rs` so it can reach
//! `Game`'s private fields. Each module that has a hook here runs from
//! `tick_corz_features` every game tick.

use crate::game::Game;
use crate::game::Screen;
use crate::mod_menu::UiAction;
use std::time::{Duration, Instant};
use sunrise_client_render::chunk::block_entity::BlockEntity;
use sunrise_core::geometry::Vec3;

impl Game<'_> {
    /// Everything the Corz modules do each game tick that `tick_mod_menu`
    /// does not already handle (combat bots, aim, crits live there).
    pub(super) fn tick_corz_features(&mut self) {
        // A menu tap that needs the world.
        match self.mod_menu.take_external_action() {
            Some(UiAction::AddFriend) => self.corz_quick_friend(),
            Some(UiAction::AddWaypoint) => self.corz_add_waypoint(),
            _ => {}
        }
        // One-shot requests raised by a key.
        if std::mem::take(&mut self.mod_menu.waypoint_requested) {
            self.corz_add_waypoint();
        }
        if std::mem::take(&mut self.mod_menu.quick_friend_requested) {
            self.corz_quick_friend();
        }
        if std::mem::take(&mut self.mod_menu.pearl_requested) {
            self.corz_key_pearl();
        }

        self.tick_zoom();
        self.tick_storage_cache();
        self.tick_trails_and_rings();
        self.tick_movement();
        self.tick_uhc_bot();
        self.tick_sword_pvp();
        self.tick_auto_pot_xp();
        self.tick_auto_clicker();
        self.tick_auto_jump_reset();
        self.tick_auto_mace();
        self.tick_trident_assist();
        self.tick_inventory_cleaner();
        self.tick_pearl_restore();
        self.tick_weather();
    }

    // ------------------------------------------------------------- zoom

    fn tick_zoom(&mut self) {
        let enabled = self.mod_menu.registry.is_enabled("zoom");
        let combat = &mut self.mod_menu.combat;
        // The key toggles; `combat.zoom` remembers the state.
        let target = if enabled && combat.zoom { 1.0 } else { 0.0 };
        let smooth = self
            .mod_menu
            .registry
            .get_feature("zoom")
            .is_none_or(|f| f.get_bool_setting("smooth"));
        if smooth {
            let cur = combat.zoom_progress;
            combat.zoom_progress = cur + (target - cur) * 0.22;
            if (target - cur).abs() < 0.01 {
                combat.zoom_progress = target;
            }
        } else {
            combat.zoom_progress = target;
        }
    }

    // ------------------------------------------------------- storage ESP

    fn tick_storage_cache(&mut self) {
        if !self.mod_menu.registry.is_enabled("storage_esp") {
            self.mod_menu.combat.storage.clear();
            return;
        }
        let now = Instant::now();
        if now.duration_since(self.mod_menu.combat.storage_at) < Duration::from_millis(500) {
            return;
        }
        self.mod_menu.combat.storage_at = now;

        let feat = self.mod_menu.registry.get_feature("storage_esp");
        let chests = feat.is_none_or(|f| f.get_bool_setting("chests"));
        let spawners = feat.is_none_or(|f| f.get_bool_setting("spawners"));
        let other = feat.is_none_or(|f| f.get_bool_setting("other"));

        let player = self.player.as_ref();
        let (px, pz) = player.map_or((0.0, 0.0), |p| (p.position.x, p.position.z));
        let radius = 112.0;
        let mut found: Vec<(u8, [f64; 3])> = Vec::new();
        for ((x, y, z), entity) in self.world.block_entities.iter_mut() {
            let dist = ((*x as f64 - px).powi(2) + (*z as f64 - pz).powi(2)).sqrt();
            if dist > radius {
                continue;
            }
            let kind = match entity {
                BlockEntity::Chest(_)
                | BlockEntity::Beehive(_)
                | BlockEntity::Vault(_)
                | BlockEntity::Crafter(_)
                | BlockEntity::Shelf(_)
                | BlockEntity::ChiseledBookshelf(_) => {
                    if chests {
                        0
                    } else {
                        continue;
                    }
                }
                BlockEntity::Spawner(_) | BlockEntity::TrialSpawner(_) => {
                    if spawners {
                        1
                    } else {
                        continue;
                    }
                }
                BlockEntity::Furnace(_)
                | BlockEntity::Brewing(_)
                | BlockEntity::Beacon(_)
                | BlockEntity::Lectern(_)
                | BlockEntity::Jukebox(_)
                | BlockEntity::CommandBlock(_)
                | BlockEntity::Campfire(_)
                | BlockEntity::EndGateway(_) => {
                    if other {
                        2
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            found.push((kind, [*x as f64 + 0.5, *y as f64 + 0.5, *z as f64 + 0.5]));
        }
        found.truncate(300);
        self.mod_menu.combat.storage = found;
    }

    // ------------------------------------------------- trails / rings

    fn tick_trails_and_rings(&mut self) {
        let Some(p) = self.player.as_ref() else {
            return;
        };
        let pos = [p.position.x, p.position.y, p.position.z];
        if self.mod_menu.registry.is_enabled("trails") {
            let len = self
                .mod_menu
                .registry
                .get_feature("trails")
                .map_or(24, |f| f.get_int_setting("length"));
            self.mod_menu.combat.push_trail(pos, len.max(4) as usize);
        } else if !self.mod_menu.combat.trails.is_empty() {
            self.mod_menu.combat.trails.clear();
        }

        // Jump rings: stamp one at the base when a jump leaves or lands.
        if self.mod_menu.registry.is_enabled("jump_circles") {
            let was_ground = self.mod_menu.combat.last_ground;
            let ground = p.ground.on_ground;
            if was_ground != ground && !p.fluids.was_touching_water {
                self.mod_menu
                    .combat
                    .push_jump_ring([pos[0], p.position.y - 0.1, pos[2]]);
            }
            self.mod_menu.combat.last_ground = ground;
        }
    }

    // ------------------------------------------------------- movement

    fn tick_movement(&mut self) {
        // Registry rows are read up front so the combat state can be borrowed
        // mutably below without a live `registry` borrow.
        let w_tap = self.mod_menu.registry.is_enabled("w_tap");
        let keep_sprint = self.mod_menu.registry.is_enabled("keep_sprint");
        let keep_sprint_only_hits = self
            .mod_menu
            .registry
            .get_feature("keep_sprint")
            .is_some_and(|f| f.get_bool_setting("only_hits"));
        let auto_walk = self.mod_menu.registry.is_enabled("auto_walk");
        let step = match self.mod_menu.registry.get_feature("step_helper") {
            Some(f) if f.enabled => Some(f.get_float_setting("height").clamp(0.5, 1.5)),
            _ => None,
        };

        // W-tap: while the window is open, sprint is released, flag and speed
        // modifier together so the server is told too. Once it closes, sprint
        // is re-engaged so a sprint hit keeps the player running.
        if w_tap {
            if self.mod_menu.combat.in_wtap() {
                if let Some(p) = self.player.as_mut() {
                    let _ = p.set_sprinting(false);
                }
            } else if self.mod_menu.combat.wtap_reengage
                && !self.mod_menu.combat.crit_active()
                && let Some(p) = self.player.as_mut()
                && p.applied_input[1] > 0.0
                && !p.shift_key_down
                && !p.mobility_restricted
            {
                self.mod_menu.combat.wtap_reengage = false;
                let _ = p.set_sprinting(true);
            }
        }

        // Keep Sprint: re-enable sprint after a hit. "Only Hits" narrows it to
        // a short window after an attack instead of every tick. Sprint is off
        // during the W-tap release, so this must not fight it.
        if keep_sprint && !self.mod_menu.combat.in_wtap() && !self.mod_menu.combat.crit_active() {
            let recent_hit = self
                .mod_menu
                .combat
                .last_attack_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(700));
            if (!keep_sprint_only_hits || recent_hit)
                && let Some(p) = self.player.as_mut()
                && p.applied_input[1] > 0.0
                && !p.shift_key_down
                && !p.mobility_restricted
            {
                let _ = p.set_sprinting(true);
            }
        }

        // Auto Walk: hold the forward key while enabled.
        if auto_walk {
            self.keys.insert(winit::keyboard::KeyCode::KeyW);
        } else {
            self.keys.remove(&winit::keyboard::KeyCode::KeyW);
        }

        // Step Assist: raise the step height with a transient attribute
        // modifier. The player's base is 0.6, so the modifier is the
        // difference, on or off.
        let (step_on, step_height) = (step.is_some(), step.unwrap_or(0.6));
        if let Some(p) = self.player.as_mut() {
            let _ = p.set_modifier(
                "minecraft:step_height",
                "starling:step_helper",
                f64::from(step_height) - 0.6,
                "add_value",
                step_on,
            );
        }
    }

    // ------------------------------------------------ sword pvp bot

    /// Sword PvP Bot: locks one target, aims at it, follows, strafes and
    /// attacks on the weapon's cooldown. The loop is a small state machine:
    /// **Approach** (sprint-jump to close), **Trade** (kite while the sword
    /// recharges, step in charged), **Pressure** (the target cannot hit back:
    /// stay on it) and **Reset** (just hit or spacing: step out). Adaptive,
    /// Combo and Neutral pick how often it presses; the target's own swings,
    /// jumps and cooldown are read to time the trade, and a stall watchdog
    /// forces the bot back in rather than backing off forever.
    fn tick_sword_pvp(&mut self) {
        let enabled = self.mod_menu.registry.is_enabled("sword_pvp");
        // The UHC Bot's emergencies (fire, a fall, a gapple) own the tick. The
        // keys are left as they are: the UHC Bot overrides them itself, and a
        // stop here would hand input back over them.
        if self.mod_menu.combat.uhc_busy {
            if !enabled {
                self.sword_pvp_stop();
            }
            return;
        }
        let playing =
            self.screen == Screen::Playing && !self.spectator() && self.container.is_none();
        if !enabled || !playing {
            self.sword_pvp_stop();
            return;
        }
        let Some(health) = self.player.as_ref().map(|p| p.health.health()) else {
            self.sword_pvp_stop();
            return;
        };
        if health <= 0.0 {
            self.sword_pvp_stop();
            return;
        }

        // Every setting is read once, before anything is mutated: the
        // registry borrow ends here and the rest of the tick is plain state.
        let feat = self.mod_menu.registry.get_feature("sword_pvp");
        let mode = feat.map_or(0, |f| f.get_enum_setting("combat_mode"));
        let w_tap = feat.is_none_or(|f| f.get_bool_setting("w_tap"));
        let hit_select = feat.is_none_or(|f| f.get_bool_setting("hit_select"));
        let read_swings = feat.is_none_or(|f| f.get_bool_setting("read_swings"));
        let read_jumps = feat.is_none_or(|f| f.get_bool_setting("read_jumps"));
        let kite = feat.is_none_or(|f| f.get_bool_setting("kite"));
        let kite_distance = feat
            .map_or(3.4, |f| f64::from(f.get_float_setting("kite_distance")))
            .clamp(2.8, 5.0);
        let jump_approach = feat.is_none_or(|f| f.get_bool_setting("jump_approach"));
        let silent_aim = feat.is_some_and(|f| f.get_bool_setting("silent_aim"));
        let backtrack = feat.is_some_and(|f| f.get_bool_setting("backtrack"));
        let backtrack_ticks = feat
            .map_or(2, |f| f.get_int_setting("backtrack_ticks"))
            .clamp(1, 5) as usize;
        let bypass_reach = feat.is_some_and(|f| f.get_bool_setting("bypass_reach"));
        let ping_adaptive = feat.is_none_or(|f| f.get_bool_setting("ping_adaptive"));
        // The server's view of the fight is about one round trip old.
        let ping = f64::from(self.own_latency().unwrap_or(0).clamp(0, 500));
        let lead = feat.is_none_or(|f| f.get_bool_setting("lead"));
        let lead_ticks = if backtrack {
            0.0
        } else if ping_adaptive {
            (ping / 50.0).round().clamp(1.0, 4.0)
        } else {
            f64::from(
                feat.map_or(2, |f| f.get_int_setting("lead_ticks"))
                    .clamp(0, 5),
            )
        };
        let jump_reset = feat.is_none_or(|f| f.get_bool_setting("jump_reset"));
        let auto_sword = feat.is_none_or(|f| f.get_bool_setting("auto_sword"));
        let spacing_setting = feat.is_none_or(|f| f.get_bool_setting("spacing"));
        let spacing_ticks = feat
            .map_or(3, |f| f.get_int_setting("spacing_ticks"))
            .clamp(1, 6);
        let view_distance = feat
            .map_or(12.0, |f| f64::from(f.get_float_setting("view_distance")))
            .clamp(4.0, 32.0);
        let smooth = feat.is_some_and(|f| f.get_enum_setting("aim_mode") == 1);
        let aim_speed = feat
            .map_or(0.35, |f| f.get_float_setting("aim_speed"))
            .clamp(0.05, 1.0);
        let reach_setting = feat
            .map_or(3.0, |f| f64::from(f.get_float_setting("reach")))
            .clamp(1.0, 4.0);
        // A laggy link means the target has moved by the time the hit is
        // checked, so edge hits are the first to miss.
        let reach = if ping_adaptive {
            (reach_setting - ping * 0.001).clamp(2.5, 4.0)
        } else {
            reach_setting
        };
        let follow = feat.is_none_or(|f| f.get_bool_setting("follow"));
        let too_close = feat
            .map_or(2.5, |f| f64::from(f.get_float_setting("too_close")))
            .clamp(1.0, 4.0);
        let back_off_setting = feat.is_some_and(|f| f.get_bool_setting("back_off"));
        let strafe_mode = feat.map_or(3, |f| f.get_enum_setting("strafe"));
        let crit_mode = feat.map_or(1, |f| f.get_enum_setting("criticals"));
        let cooldown_sync = feat.is_none_or(|f| f.get_bool_setting("cooldown_sync"));
        let aps = feat
            .map_or(10.0, |f| f.get_float_setting("aps"))
            .clamp(1.0, 20.0);
        let sprint_reset = feat.is_none_or(|f| f.get_bool_setting("sprint_reset"));
        let sprint_reset_ticks = feat
            .map_or(2, |f| f.get_int_setting("sprint_reset_ticks"))
            .clamp(1, 6) as u64;

        // Ticks since the last damage taken.
        {
            let combat = &mut self.mod_menu.combat;
            combat.sword_pvp_since_hurt = combat.sword_pvp_since_hurt.saturating_add(1);
        }
        let hurt = health + 0.3 < self.mod_menu.combat.sword_pvp_last_health;
        if hurt {
            self.mod_menu.combat.sword_pvp_since_hurt = 0;
        }
        self.mod_menu.combat.sword_pvp_last_health = health;
        let since_hurt = self.mod_menu.combat.sword_pvp_since_hurt;

        let Some((p_pos, p_yaw, p_pitch, restricted, on_ground)) = self.player.as_ref().map(|p| {
            (
                [p.position.x, p.position.y, p.position.z],
                p.yaw,
                p.pitch,
                p.mobility_restricted,
                p.ground.on_ground,
            )
        }) else {
            self.sword_pvp_stop();
            return;
        };

        // Jump Reset: cut the knockback of the hit just taken.
        if hurt
            && jump_reset
            && on_ground
            && !restricted
            && !self.mod_menu.combat.crit_active()
            && let Some(p) = self.player.as_mut()
        {
            p.auto_jump_time = 1;
        }

        // Keep the locked target while it is alive and close enough.
        let locked = self.mod_menu.combat.sword_pvp_target.and_then(|(i, id)| {
            let m = self.mobs.get(i)?;
            if m.id != id || m.removed || m.health <= 0.0 {
                return None;
            }
            let (dx, dy, dz) = (
                m.position.x - p_pos[0],
                m.position.y - p_pos[1],
                m.position.z - p_pos[2],
            );
            (dx * dx + dy * dy + dz * dz <= view_distance * view_distance).then_some((i, id))
        });

        let target = match locked {
            Some(locked) => Some(locked),
            None => {
                let mobs_iter = self.mobs.iter().enumerate().map(|(i, m)| {
                    (
                        i,
                        m.id,
                        m.kind.id.as_str(),
                        m.custom_name.as_deref(),
                        [m.position.x, m.position.y, m.position.z],
                        m.health,
                        m.kind.max_health,
                    )
                });
                self.mod_menu
                    .combat
                    .find_target_for(
                        "sword_pvp",
                        &self.mod_menu.registry,
                        p_pos,
                        p_yaw,
                        p_pitch,
                        mobs_iter,
                    )
                    .map(|c| (c.index, c.id))
            }
        };
        self.mod_menu.combat.sword_pvp_target = target;
        let Some((index, _)) = target else {
            self.sword_pvp_stop();
            return;
        };

        // Auto Sword: a sword in the hand is the one thing every hit needs.
        if auto_sword
            && !self.held().is_some_and(|s| (&*s.item).contains("sword"))
            && let Some(slot) = (0..9).find(|&slot| {
                self.inventory
                    .get(slot)
                    .and_then(|st| st.as_ref())
                    .is_some_and(|st| (&*st.item).contains("sword"))
            })
        {
            self.selected = slot;
        }

        // Aim at the target's hitbox centre, led by its velocity: the server
        // sees the target a little behind, so a strafing player is met where
        // they will be, kept on the near edge of the box.
        let Some(eye) = self.eye_position() else {
            self.sword_pvp_stop();
            return;
        };
        let bounds = self.mobs[index].bounds();
        let center = bounds.center();
        let (vel, target_hurt) = {
            let m = &self.mobs[index];
            ([m.velocity.x, m.velocity.y, m.velocity.z], m.hurt_time)
        };
        // Backtrack: keep a short history and aim at where the target was.
        let target_id = self.mobs[index].id;
        {
            let combat = &mut self.mod_menu.combat;
            if combat.sword_pvp_history_id != target_id {
                combat.sword_pvp_history.clear();
                combat.sword_pvp_history_id = target_id;
                combat.sword_pvp_reach_bias = 0.0;
                combat.sword_pvp_misses = 0;
                combat.sword_pvp_attack_health = None;
                combat.sword_pvp_since_attack = 0;
                combat.sword_pvp_push_ticks = 0;
            }
            combat
                .sword_pvp_history
                .push([center.x, center.y, center.z]);
            if combat.sword_pvp_history.len() > 8 {
                combat.sword_pvp_history.remove(0);
            }
        }
        let base = if backtrack {
            let combat = &self.mod_menu.combat;
            let n = combat.sword_pvp_history.len();
            let back = backtrack_ticks.min(n.saturating_sub(1));
            combat
                .sword_pvp_history
                .get(n - 1 - back)
                .copied()
                .unwrap_or([center.x, center.y, center.z])
        } else {
            [center.x, center.y, center.z]
        };
        let mut aim = base;
        if lead && lead_ticks > 0.0 {
            aim[0] += (vel[0] * lead_ticks).clamp(-0.35, 0.35);
            aim[1] += (vel[1] * lead_ticks).clamp(-0.2, 0.2);
            aim[2] += (vel[2] * lead_ticks).clamp(-0.35, 0.35);
        }
        let (want_yaw, want_pitch) = crate::mod_menu::combat::look_at(eye, aim);
        // Silent Aim turns the rotation the server is told and leaves the
        // camera alone; the body still faces the target either way.
        let (base_yaw, base_pitch) = self
            .mod_menu
            .combat
            .silent_look
            .unwrap_or((self.yaw, self.pitch));
        let (mut yaw, mut pitch) = (base_yaw, base_pitch);
        if smooth {
            let dyaw = crate::mod_menu::combat::wrap_degrees(want_yaw - yaw);
            yaw = crate::mod_menu::combat::wrap_degrees(yaw + dyaw * aim_speed);
            pitch = (pitch + (want_pitch - pitch) * aim_speed).clamp(-90.0, 90.0);
        } else {
            yaw = want_yaw;
            pitch = want_pitch;
        }
        if silent_aim {
            self.mod_menu.combat.silent_look = Some((yaw, pitch));
        } else {
            self.mod_menu.combat.silent_look = None;
            self.yaw = yaw;
            self.pitch = pitch;
            if let Some(p) = self.player.as_mut() {
                p.yaw = yaw;
                p.pitch = pitch;
            }
        }

        let dist = bounds
            .distance_squared_to_point(Vec3::new(eye[0], eye[1], eye[2]))
            .sqrt();
        // Keep the Target HUD pointed at the bot's own target.
        if let Some(m) = self.mobs.get(index) {
            let name = m
                .custom_name
                .clone()
                .unwrap_or_else(|| m.kind.id.trim_start_matches("minecraft:").to_string());
            self.mod_menu.combat.current_target = Some(crate::mod_menu::combat::TargetCandidate {
                index,
                id: m.id,
                name,
                kind: m.kind.id.clone(),
                position: [m.position.x, m.position.y, m.position.z],
                distance: dist as f32,
                health: m.health,
                max_health: m.kind.max_health,
                angle: 0.0,
            });
        }

        // Server-time reach: the hit is checked where the target will be when
        // it arrives, not where it is drawn now.
        let server_ticks = (ping / 100.0).clamp(0.0, 3.0);
        let server_dist = {
            let dx = base[0] + vel[0] * server_ticks - eye[0];
            let dy = base[1] + vel[1] * server_ticks - eye[1];
            let dz = base[2] + vel[2] * server_ticks - eye[2];
            (dx * dx + dy * dy + dz * dz).sqrt()
        };
        // A hit the server refused trims the reach: ping and server reach
        // checks make the edge unreliable, so step in instead of whiffing.
        let target_health = self.mobs[index].health;
        if let Some((hp, at)) = self.mod_menu.combat.sword_pvp_attack_health
            && at.elapsed() >= Duration::from_millis(400)
        {
            let combat = &mut self.mod_menu.combat;
            if target_health + 0.05 < hp {
                combat.sword_pvp_misses = 0;
                combat.sword_pvp_reach_bias = (combat.sword_pvp_reach_bias - 0.05).max(0.0);
            } else {
                combat.sword_pvp_misses += 1;
                if combat.sword_pvp_misses >= 2 {
                    combat.sword_pvp_misses = 0;
                    combat.sword_pvp_reach_bias = (combat.sword_pvp_reach_bias + 0.1).min(0.6);
                }
            }
            combat.sword_pvp_attack_health = None;
        }
        let attack_reach = (reach - self.mod_menu.combat.sword_pvp_reach_bias).max(2.2);
        let in_reach =
            server_dist <= attack_reach && (bypass_reach || self.within_attack_range(&bounds));
        // Corz/WaveDog: a hit needs a clear eye ray to the body, not just the
        // right distance. A wall between the two is not a reach problem.
        let line_clear = self.eye_position().is_some_and(|eye| {
            let (dx, dy, dz) = (center.x - eye[0], center.y - eye[1], center.z - eye[2]);
            let len = (dx * dx + dy * dy + dz * dz).sqrt();
            len < 0.05 || {
                let dir = [dx / len, dy / len, dz / len];
                self.clip_ray(eye, dir, (len - 0.15).max(0.0)).is_none()
            }
        });

        // Opponent model: their swing interval and whether they are falling
        // on us. A player who spams swings has a shorter window than the
        // default 12 ticks; a falling one is about to land a crit.
        let swinging = self.mobs[index].is_swinging();
        let mut gap = self
            .mod_menu
            .combat
            .sword_pvp_enemy_swing_gap
            .saturating_add(1);
        let mut swing_ticks = self
            .mod_menu
            .combat
            .sword_pvp_target_swing_ticks
            .saturating_sub(1);
        if read_swings && swinging && !self.mod_menu.combat.sword_pvp_target_was_swinging {
            let avg = self.mod_menu.combat.sword_pvp_enemy_swing_avg;
            if gap < 40 {
                self.mod_menu.combat.sword_pvp_enemy_swing_avg = if avg <= 0.0 {
                    gap as f32
                } else {
                    avg * 0.7 + gap as f32 * 0.3
                };
            }
            gap = 0;
            let window = self.mod_menu.combat.sword_pvp_enemy_swing_avg;
            swing_ticks = if window > 0.0 {
                (window as i32).clamp(6, 14)
            } else {
                12
            };
        }
        self.mod_menu.combat.sword_pvp_enemy_swing_gap = gap;
        self.mod_menu.combat.sword_pvp_target_was_swinging = swinging;
        self.mod_menu.combat.sword_pvp_target_swing_ticks = swing_ticks;
        let their_window = swing_ticks > 0;
        let enemy_falling = self.mobs.get(index).is_some_and(|m| {
            !m.ground.on_ground && m.velocity.y < -0.05 && m.position.y > p_pos[1] + 0.2
        });

        // Pre-jump their crit: a falling target lands its hit in a tick or
        // two, and jumping then is the same jump reset as being hit.
        if read_jumps
            && enemy_falling
            && dist < reach + 0.8
            && on_ground
            && !restricted
            && !self.mod_menu.combat.crit_active()
            && let Some(p) = self.player.as_mut()
        {
            p.auto_jump_time = 1;
        }

        // Stall watchdog: an AI that backs off forever is worse than one that
        // trades badly. If no hit has gone out for two seconds while the
        // target is close, force the bot back in and let the next hit through.
        self.mod_menu.combat.sword_pvp_since_attack = self
            .mod_menu
            .combat
            .sword_pvp_since_attack
            .saturating_add(1);
        if self.mod_menu.combat.sword_pvp_since_attack > 40 && dist <= reach + 1.5 {
            self.mod_menu.combat.sword_pvp_push_ticks = 12;
            self.mod_menu.combat.sword_pvp_since_attack = 0;
        } else if self.mod_menu.combat.sword_pvp_since_attack > 60 {
            // Three seconds without a hit is a bug, not a tactic: chase hard.
            self.mod_menu.combat.sword_pvp_push_ticks = 20;
            self.mod_menu.combat.sword_pvp_since_attack = 0;
        }
        let pushing = self.mod_menu.combat.sword_pvp_push_ticks > 0;
        if pushing {
            self.mod_menu.combat.sword_pvp_push_ticks -= 1;
        }

        // Attack readiness, read before movement so the bot can kite while
        // the sword recharges.
        let charge = self.mod_attack_strength_scale();
        let charged = if cooldown_sync {
            charge > 0.9
        } else {
            self.mod_menu
                .combat
                .last_attack_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs_f32(1.0 / aps))
        };
        // Our copy of the hurt window is ping-old: wait less on a laggy link.
        let hurt_lag = if ping_adaptive {
            (ping / 50.0).round().clamp(0.0, 4.0) as i32
        } else {
            0
        };
        // Only this bot's own hurt-window wait holds a hit. Another module's
        // click lock (Kill Aura's Hit Select) must not freeze the bot.
        let hurt_blocked = !pushing
            && ((hit_select && target_hurt > hurt_lag)
                || (self.mod_menu.registry.is_enabled("hit_select")
                    && self.hit_select_holds(index)));
        let ready = charged && !hurt_blocked;

        // The state machine. A charged sword inside reach always fights: it
        // presses when the target cannot answer and trades otherwise. Only a
        // sword that cannot hit yet may reset, approach or wait. Low health
        // never disengages in a sword duel with no healing: the bot only
        // resets briefly and comes back in.
        let base_pressure = match mode {
            1 => true,
            2 => target_health <= 6.0,
            _ => (health > 8.0 && since_hurt > 6) || target_health <= 6.0,
        };
        let can_hit = in_reach && ready && line_clear;
        let state = if can_hit {
            if their_window || base_pressure || pushing {
                crate::mod_menu::combat::SwordPvpState::Pressure
            } else {
                crate::mod_menu::combat::SwordPvpState::Trade
            }
        } else if (mode != 1 && since_hurt <= 2) || self.mod_menu.combat.sword_pvp_retreat_ticks > 0
        {
            crate::mod_menu::combat::SwordPvpState::Reset
        } else if !in_reach {
            crate::mod_menu::combat::SwordPvpState::Approach
        } else {
            crate::mod_menu::combat::SwordPvpState::Trade
        };
        self.mod_menu.combat.sword_pvp_state = state;
        let pressure = state == crate::mod_menu::combat::SwordPvpState::Pressure;

        // Backing off only matters while the sword is still charging: a
        // charged hit is always worth taking over the target's combo.
        let back_off = back_off_setting && !ready && !pressure && !pushing && since_hurt < 6;
        // Spacing: step back out of reach for a few ticks after a hit.
        let retreating = self.mod_menu.combat.sword_pvp_retreat_ticks > 0;
        if retreating {
            self.mod_menu.combat.sword_pvp_retreat_ticks -= 1;
        }
        // Kite: step out while the sword recharges, step back in charged.
        // Standing in reach with an empty cooldown is a free hit taken.
        // Is the target running away? Then kiting is wrong and the chase
        // should jump more often.
        let away = vel[0] * (center.x - p_pos[0]) + vel[2] * (center.z - p_pos[2]) > 0.01;
        // Kite only while the sword is well short of ready; from about half a
        // charge the bot walks back in so the hit lands on time.
        let kiting = kite
            && state == crate::mod_menu::combat::SwordPvpState::Trade
            && !ready
            && !pushing
            && charge < 0.55
            && !away
            && !restricted
            && dist <= reach + 0.6
            && dist < kite_distance;
        // Step out of a falling crit, and out of point-blank while the
        // sword is still charging.
        let dodging = !pushing
            && !ready
            && ((enemy_falling && dist < reach + 0.6) || (dist < 1.3 && charge > 0.35));
        let backing = (!pushing && state == crate::mod_menu::combat::SwordPvpState::Reset)
            || retreating
            || kiting
            || dodging;
        let forward = follow && !backing && !back_off && dist > too_close;

        // Sprint-jump to close a long gap; never inside reach.
        if jump_approach
            && state == crate::mod_menu::combat::SwordPvpState::Approach
            && dist > if away { 3.0 } else { 4.0 }
            && on_ground
            && !restricted
            && !self.mod_menu.combat.crit_active()
            && self
                .mod_menu
                .combat
                .sword_pvp_jump_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
        {
            self.mod_menu.combat.sword_pvp_jump_at = Some(Instant::now());
            if let Some(p) = self.player.as_mut() {
                p.auto_jump_time = 1;
            }
        }

        // Strafe: circle the target, pick random sides, or only while it is
        // hitting us (pressure strafes all the time). Circle keeps its side
        // until the target turns to face it.
        let mut dir: i8 = 0;
        if strafe_mode > 0 && !retreating && !away && dist <= reach + 3.0 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            match strafe_mode {
                1 => {
                    let to_me = crate::mod_menu::combat::look_at([aim[0], aim[1], aim[2]], p_pos).0;
                    let diff = crate::mod_menu::combat::wrap_degrees(to_me - self.mobs[index].yaw);
                    let current = self.mod_menu.combat.sword_pvp_strafe;
                    dir = if diff.abs() < 15.0 && current != 0 {
                        current
                    } else if diff < 0.0 {
                        1
                    } else {
                        -1
                    };
                    self.mod_menu.combat.sword_pvp_strafe = dir;
                }
                2 => {
                    let combat = &mut self.mod_menu.combat;
                    if combat.sword_pvp_strafe_ticks <= 0 {
                        combat.sword_pvp_strafe_ticks = 5 + (nanos % 20) as i32;
                        combat.sword_pvp_strafe = if nanos % 2 == 0 { -1 } else { 1 };
                    }
                    dir = combat.sword_pvp_strafe;
                }
                _ => {
                    if since_hurt <= 40 || pressure {
                        let combat = &mut self.mod_menu.combat;
                        if combat.sword_pvp_strafe_ticks <= 0 || combat.sword_pvp_strafe == 0 {
                            combat.sword_pvp_strafe_ticks = 5 + (nanos % 20) as i32;
                            combat.sword_pvp_strafe = if nanos % 2 == 0 { -1 } else { 1 };
                        }
                        dir = combat.sword_pvp_strafe;
                    }
                }
            }
        }
        self.mod_menu.combat.sword_pvp_strafe_ticks = self
            .mod_menu
            .combat
            .sword_pvp_strafe_ticks
            .saturating_sub(1);

        // Sprint, held off during a crit, a W-tap or a sprint reset.
        let crit_running = self.mod_menu.combat.crit_active();
        let sprint_hold = self.mod_menu.combat.sword_pvp_sprint_hold();
        let want_sprint = forward && !crit_running && !sprint_hold && !restricted;
        if let Some(p) = self.player.as_mut()
            && p.sprinting != want_sprint
        {
            let _ = p.set_sprinting(want_sprint);
        }

        self.sword_pvp_apply_keys(forward, backing, dir < 0, dir > 0);

        // Attack only when the charge, the hurt window, the reach and the
        // state all agree; readiness was read before movement for kiting.
        if !in_reach
            || !line_clear
            || !ready
            || (state == crate::mod_menu::combat::SwordPvpState::Reset && !pushing)
        {
            return;
        }

        // Crits are the damage play; a W-tap is the pressure play. Close in,
        // or just after taking a hit, the bot taps instead of jumping.
        let crit_here = crit_mode > 0 && (crit_running || (dist > 2.2 && since_hurt > 10));
        if crit_here {
            if !self.sword_pvp_crit_gate(crit_mode) {
                return;
            }
        } else if w_tap
            && !self.mod_menu.combat.sword_pvp_wtap_pending
            && self.player.as_ref().is_some_and(|p| p.sprinting)
        {
            // Release sprint now. The server learns it from this tick's
            // movement packet, which goes out after the attack packet, so the
            // hit has to wait one tick to land as a W-tap.
            if let Some(p) = self.player.as_mut() {
                let _ = p.set_sprinting(false);
            }
            self.mod_menu.combat.sword_pvp_wtap_until =
                Some(Instant::now() + Duration::from_millis(120));
            self.mod_menu.combat.sword_pvp_wtap_pending = true;
            return;
        }

        if self.remote.is_some() {
            self.remote_attack_mob(index, false);
        } else {
            self.attack_mob(index);
            self.swing_arm();
        }
        self.mod_menu.combat.note_attack(&self.mod_menu.registry);
        self.mod_menu.combat.sword_pvp_attack_health = Some((target_health, Instant::now()));
        self.mod_menu.combat.sword_pvp_since_attack = 0;
        self.mod_menu.combat.sword_pvp_crit_started = None;
        self.mod_menu.combat.sword_pvp_wtap_until = None;
        self.mod_menu.combat.sword_pvp_wtap_pending = false;

        // Spacing is the neutral-game tool; pressure keeps the bot on the
        // target and follows the knockback instead.
        if spacing_setting && mode == 2 && !pressure && !away {
            self.mod_menu.combat.sword_pvp_retreat_ticks = spacing_ticks;
        }

        if pressure {
            // Stay in sprint so the bot rides the knockback back into reach.
            if let Some(p) = self.player.as_mut()
                && !p.sprinting
                && !p.mobility_restricted
            {
                let _ = p.set_sprinting(true);
            }
        } else if sprint_reset {
            self.mod_menu.combat.sword_pvp_sprint_until =
                Some(Instant::now() + Duration::from_millis(sprint_reset_ticks * 50));
            if let Some(p) = self.player.as_mut() {
                let _ = p.set_sprinting(false);
            }
        }
    }

    /// The bot's crit sequence: release sprint, ask for a jump, then hit once
    /// the client itself is falling. `true` means the hit may go out now.
    fn sword_pvp_crit_gate(&mut self, mode: usize) -> bool {
        if mode == 0 {
            self.mod_menu.combat.sword_pvp_crit_started = None;
            return true;
        }
        // A jump that never found a fall (a low ceiling) must not stall the
        // bot: skip crits for a moment and just hit.
        if self
            .mod_menu
            .combat
            .sword_pvp_crit_skip_until
            .is_some_and(|t| Instant::now() < t)
        {
            self.mod_menu.combat.sword_pvp_crit_started = None;
            return true;
        }
        let (started, falling, on_ground) = {
            let combat = &self.mod_menu.combat;
            (
                combat.sword_pvp_crit_started,
                combat.is_falling,
                combat.is_on_ground,
            )
        };
        if let Some(at) = started {
            if at.elapsed() >= Duration::from_millis(1200) {
                self.mod_menu.combat.sword_pvp_crit_started = None;
                self.mod_menu.combat.sword_pvp_crit_skip_until =
                    Some(Instant::now() + Duration::from_secs(4));
                return true;
            }
            if falling {
                self.mod_menu.combat.sword_pvp_crit_started = None;
                return true;
            }
            if on_ground {
                let scale = self.mod_attack_strength_scale();
                if scale > 0.9
                    && !self.crit_blocked()
                    && let Some(p) = self.player.as_mut()
                {
                    p.auto_jump_time = 1;
                }
            }
            return false;
        }
        if falling {
            return true;
        }
        if self.crit_blocked() {
            return true;
        }
        if self.mod_attack_strength_scale() <= 0.9 {
            return false;
        }
        if on_ground && let Some(p) = self.player.as_mut() {
            p.auto_jump_time = 1;
        }
        if let Some(p) = self.player.as_mut() {
            let _ = p.set_sprinting(false);
        }
        self.mod_menu.combat.sword_pvp_crit_started = Some(Instant::now());
        false
    }

    /// Force this tick's movement keys, layered over the player's own input.
    fn sword_pvp_apply_keys(&mut self, forward: bool, back: bool, left: bool, right: bool) {
        use winit::keyboard::KeyCode;
        for (key, down) in [
            (KeyCode::KeyW, forward),
            (KeyCode::KeyS, back),
            (KeyCode::KeyA, left),
            (KeyCode::KeyD, right),
        ] {
            self.keys.override_down(key, down);
        }
        self.mod_menu.combat.sword_pvp_active = true;
    }

    /// Hand the movement keys back and drop the lock when the bot stops.
    fn sword_pvp_stop(&mut self) {
        if self.mod_menu.combat.sword_pvp_active {
            use winit::keyboard::KeyCode;
            for key in [KeyCode::KeyW, KeyCode::KeyS, KeyCode::KeyA, KeyCode::KeyD] {
                self.keys.resume_device_input(&key);
            }
        }
        self.mod_menu.combat.sword_pvp_active = false;
        self.mod_menu.combat.sword_pvp_target = None;
        self.mod_menu.combat.sword_pvp_strafe = 0;
        self.mod_menu.combat.sword_pvp_strafe_ticks = 0;
        self.mod_menu.combat.sword_pvp_retreat_ticks = 0;
        self.mod_menu.combat.sword_pvp_sprint_until = None;
        self.mod_menu.combat.sword_pvp_wtap_until = None;
        self.mod_menu.combat.sword_pvp_wtap_pending = false;
        self.mod_menu.combat.sword_pvp_state = crate::mod_menu::combat::SwordPvpState::Approach;
        self.mod_menu.combat.sword_pvp_target_swing_ticks = 0;
        self.mod_menu.combat.sword_pvp_target_was_swinging = false;
        self.mod_menu.combat.sword_pvp_enemy_swing_gap = 0;
        self.mod_menu.combat.sword_pvp_enemy_swing_avg = 0.0;
        self.mod_menu.combat.sword_pvp_jump_at = None;
        self.mod_menu.combat.sword_pvp_history.clear();
        self.mod_menu.combat.sword_pvp_history_id = 0;
        self.mod_menu.combat.sword_pvp_since_attack = 0;
        self.mod_menu.combat.sword_pvp_push_ticks = 0;
        self.mod_menu.combat.sword_pvp_misses = 0;
        self.mod_menu.combat.sword_pvp_reach_bias = 0.0;
        self.mod_menu.combat.sword_pvp_attack_health = None;
        self.mod_menu.combat.silent_look = None;
        self.mod_menu.combat.sword_pvp_crit_started = None;
        self.mod_menu.combat.sword_pvp_crit_skip_until = None;
    }

    // ------------------------------------------------ auto pot / xp

    fn tick_auto_pot_xp(&mut self) {
        let now = Instant::now();
        let health = self.player.as_ref().map_or(20.0, |p| p.health.health());
        let reg = &self.mod_menu.registry;
        let pot = reg.is_enabled("auto_pot");
        let pot_threshold = reg
            .get_feature("auto_pot")
            .map_or(10.0, |f| f.get_float_setting("health"));
        let pot_delay = reg
            .get_feature("auto_pot")
            .map_or(500, |f| f.get_int_setting("delay")) as u64;
        let xp = reg.is_enabled("auto_xp");
        let xp_delay = reg
            .get_feature("auto_xp")
            .map_or(250, |f| f.get_int_setting("delay")) as u64;

        // Auto Pot: splash an instant-health potion when low.
        if pot
            && health < pot_threshold
            && now.duration_since(self.mod_menu.combat.pot_at) >= Duration::from_millis(pot_delay)
        {
            if let Some(slot) = self.find_hotbar("minecraft:splash_potion") {
                self.mod_menu.combat.pot_at = now;
                self.selected = slot;
                let _ = self.use_item();
            }
        }

        // Auto XP: throw experience bottles when a Mending item is worn down.
        if xp
            && self.worn_item_low()
            && now.duration_since(self.mod_menu.combat.xp_at) >= Duration::from_millis(xp_delay)
        {
            if let Some(slot) = self.find_hotbar("minecraft:experience_bottle") {
                self.mod_menu.combat.xp_at = now;
                self.selected = slot;
                let _ = self.use_item();
            }
        }
    }

    fn worn_item_low(&self) -> bool {
        let Some(p) = self.player.as_ref() else {
            return false;
        };
        let Some(stack) = &self.offhand else {
            return false;
        };
        // A rough rule: a damaged item with damage >= 25% of a full stack.
        stack.damage >= 30 && p.health.health() > 6.0
    }

    fn find_hotbar(&self, id: &str) -> Option<usize> {
        (0..9).find(|&s| {
            self.inventory
                .get(s)
                .and_then(|st| st.as_ref())
                .is_some_and(|st| &*st.item == id)
        })
    }

    // ----------------------------------------------------- key pearl

    fn tick_pearl_restore(&mut self) {
        let now = Instant::now();
        let combat = &mut self.mod_menu.combat;
        if let Some((slot, at)) = combat.pearl_restore {
            if now.duration_since(at) >= Duration::from_millis(300) {
                combat.pearl_restore = None;
                self.selected = slot.min(8);
            }
        }
    }

    fn corz_key_pearl(&mut self) {
        let Some(slot) = self.find_hotbar("minecraft:ender_pearl") else {
            return;
        };
        if !self.mod_menu.registry.is_enabled("key_pearl") {
            return;
        }
        let prev = self.selected;
        self.selected = slot;
        let _ = self.use_item();
        self.mod_menu.combat.pearl_restore = Some((prev, Instant::now()));
    }

    // --------------------------------------------------- auto clicker

    fn tick_auto_clicker(&mut self) {
        if !self.mod_menu.registry.is_enabled("auto_clicker") {
            return;
        }
        let feat = self.mod_menu.registry.get_feature("auto_clicker");
        let require_mouse = feat.is_none_or(|f| f.get_bool_setting("require_mouse"));
        let weapons_only = feat.is_none_or(|f| f.get_bool_setting("only_weapons"));
        if require_mouse && !self.mapped_key_down("key.attack") {
            return;
        }
        if weapons_only {
            let weapon = self.held().is_some_and(|s| {
                let id = &*s.item;
                id.contains("sword")
                    || id.contains("axe")
                    || id.contains("spear")
                    || id.contains("mace")
                    || id.contains("trident")
            });
            if !weapon {
                return;
            }
        }
        if self.mod_menu.combat.clicks_held() {
            return;
        }
        if self
            .mod_menu
            .combat
            .should_auto_click(&self.mod_menu.registry)
        {
            // A server's world takes the click it would take from a finger
            // (crits queue inside it); a local world hits directly.
            if self.remote.is_some() {
                self.remote_start_attack();
            } else {
                self.attack();
            }
        }
    }

    // ----------------------------------------------- auto jump reset

    fn tick_auto_jump_reset(&mut self) {
        if !self.mod_menu.registry.is_enabled("auto_jump_reset") {
            self.mod_menu.combat.last_health =
                self.player.as_ref().map_or(20.0, |p| p.health.health());
            return;
        }
        let Some(p) = self.player.as_mut() else {
            return;
        };
        let health = p.health.health();
        let on_ground = p.ground.on_ground;
        let restricted = p.mobility_restricted;
        let combat = &mut self.mod_menu.combat;
        let dropped = combat.last_health - health;
        combat.last_health = health;
        if dropped > 0.3 && on_ground && !restricted {
            let chance = self
                .mod_menu
                .registry
                .get_feature("auto_jump_reset")
                .map_or(100, |f| f.get_int_setting("chance"));
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            if ((nanos % 100) as i32) < chance.clamp(0, 100) {
                // Jump for this tick through the movement system, the same
                // path the crits use, so the server sees the jump too.
                p.auto_jump_time = 1;
            }
        }
    }

    // --------------------------------------------------- auto mace

    /// Auto Mace: when falling with a held mace, smash the target under the
    /// crosshair once the fall is long enough. "Stun Slam" strips a raised
    /// shield with an axe first.
    fn tick_auto_mace(&mut self) {
        if !self.mod_menu.registry.is_enabled("auto_mace") {
            return;
        }
        let (min_fall, only_players, stun_slam) =
            match self.mod_menu.registry.get_feature("auto_mace") {
                Some(f) => (
                    f.get_float_setting("min_fall").clamp(0.5, 5.0),
                    f.get_bool_setting("only_players"),
                    f.get_bool_setting("stun_slam"),
                ),
                None => (1.5, true, false),
            };
        let Some((index, _, _)) = self.mob_hit() else {
            return;
        };
        if index >= self.mobs.len() || self.mobs[index].removed || self.mobs[index].health <= 0.0 {
            return;
        }
        if only_players && self.mobs[index].kind.id != "minecraft:player" {
            return;
        }
        let falling = self.player.as_ref().is_some_and(|p| {
            !p.ground.on_ground && p.fall_distance >= f64::from(min_fall) && !p.fall_flying
        });
        if !falling {
            return;
        }
        if stun_slam {
            use sunrise_core::use_animation::UseAnimation;
            let blocking = self.mobs[index].extra.using_item > 0
                && self.mobs[index].extra.use_animation == UseAnimation::Block;
            if blocking {
                // Swap to an axe to strip the raised shield first.
                if let Some(axe) = (0..9).find(|&s| {
                    self.inventory
                        .get(s)
                        .and_then(|st| st.as_ref())
                        .is_some_and(|st| {
                            let id = &*st.item;
                            id.contains("axe") && !id.contains("pickaxe") && !id.contains("shield")
                        })
                }) {
                    self.selected = axe;
                    self.mod_attack_mob(index, false);
                    return;
                }
            }
        }
        if self.held().is_some_and(|s| &*s.item == "minecraft:mace") {
            self.mod_attack_mob(index, false);
        }
    }

    // ------------------------------------------------- trident assist

    /// Trident Assist: throws a charged trident at the target under the
    /// crosshair, or riptides toward it in water or rain.
    fn tick_trident_assist(&mut self) {
        let (auto_throw, auto_riptide, charge) =
            match self.mod_menu.registry.get_feature("trident_assist") {
                Some(f) if f.enabled => (
                    f.get_bool_setting("auto_throw"),
                    f.get_bool_setting("auto_riptide"),
                    f.get_int_setting("charge").clamp(50, 100),
                ),
                _ => return,
            };
        if !auto_throw && !auto_riptide {
            return;
        }
        // Only while a trident is held and a live target sits under the
        // crosshair (a thrown trident needs a line to fly).
        let riptide = match self.held() {
            Some(s) if &*s.item == "minecraft:trident" => {
                s.enchantment_level("minecraft:riptide") > 0
            }
            _ => return,
        };
        let Some((index, _, _)) = self.mob_hit() else {
            return;
        };
        if index >= self.mobs.len() || self.mobs[index].removed || self.mobs[index].health <= 0.0 {
            return;
        }
        // Riptide and the throw each have a short internal cooldown, so a held
        // click does not spam packets.
        let now = Instant::now();
        if now.duration_since(self.mod_menu.combat.trident_at) < Duration::from_millis(500) {
            return;
        }
        if riptide {
            if !auto_riptide {
                return;
            }
            let wet = self
                .player
                .as_ref()
                .is_some_and(|p| p.fluids.was_touching_water);
            if !wet && !self.world.weather.raining {
                return;
            }
        } else {
            if !auto_throw {
                return;
            }
            // Wait for the attack charge to reach the configured percent.
            if self.mod_menu.combat.attack_cooldown_scale * 100.0 < charge as f32 {
                return;
            }
        }
        self.mod_menu.combat.trident_at = now;
        let _ = self.use_item();
    }

    // ------------------------------------------- inventory cleaner

    /// Inventory Cleaner: throws small junk stacks out of the pack, keeping
    /// tools, food and building blocks while their settings are on.
    fn tick_inventory_cleaner(&mut self) {
        if !self.mod_menu.registry.is_enabled("inventory_cleaner") {
            return;
        }
        let now = Instant::now();
        if now.duration_since(self.mod_menu.combat.cleaner_at) < Duration::from_millis(600) {
            return;
        }
        self.mod_menu.combat.cleaner_at = now;
        let (keep_tools, keep_food, keep_blocks, threshold) =
            match self.mod_menu.registry.get_feature("inventory_cleaner") {
                Some(f) => (
                    f.get_bool_setting("keep_tools"),
                    f.get_bool_setting("keep_food"),
                    f.get_bool_setting("keep_blocks"),
                    f.get_int_setting("threshold").clamp(1, 8) as u32,
                ),
                None => (true, true, true, 2),
            };
        let slot = {
            let items = self.items();
            (9..36).find(|&slot| {
                let Some(stack) = self.inventory.get(slot).and_then(|s| s.as_ref()) else {
                    return false;
                };
                if stack.count >= threshold {
                    return false;
                }
                let info = items.get(&stack.item);
                let protected = (keep_tools && is_tool(&stack.item))
                    || (keep_food && info.is_some_and(|i| i.food.is_some()))
                    || (keep_blocks && info.is_some_and(|i| i.block.is_some()));
                !protected
            })
        };
        let Some(slot) = slot else {
            return;
        };
        // One Throw click per sweep; the menu engine drops the whole stack.
        self.menu_ops(&[(Some(slot), 1, sunrise_client::menu::Input::Throw)]);
    }

    // --------------------------------------------------- weather

    fn tick_weather(&mut self) {
        if !self.mod_menu.registry.is_enabled("weather_changer") {
            return;
        }
        let choice = self
            .mod_menu
            .registry
            .get_feature("weather_changer")
            .map_or(0, |f| f.get_enum_setting("weather"));
        let w = &mut self.world.weather;
        match choice {
            1 => {
                w.raining = true;
                w.thundering = false;
                w.rain_level = (1.0, 1.0);
                w.thunder_level = (0.0, 0.0);
            }
            2 => {
                w.raining = true;
                w.thundering = true;
                w.rain_level = (1.0, 1.0);
                w.thunder_level = (1.0, 1.0);
            }
            _ => {
                w.raining = false;
                w.thundering = false;
                w.rain_level = (0.0, 0.0);
                w.thunder_level = (0.0, 0.0);
            }
        }
    }

    // ------------------------------------------------------ auto tool

    /// Picks the fastest hotbar tool for `block_name`, as Player.getDestroySpeed
    /// would, and selects it.
    pub(super) fn mod_auto_tool(&mut self, block_name: &str) {
        if !self.mod_menu.registry.is_enabled("auto_tool") {
            return;
        }
        let mut best: Option<(usize, f32)> = None;
        for slot in 0..9 {
            let Some(stack) = self.inventory.get(slot).and_then(|s| s.as_ref()) else {
                continue;
            };
            if !is_tool(&stack.item) {
                continue;
            }
            let speed = self.items().mining_speed(Some(stack), block_name);
            if speed > 1.0 && best.is_none_or(|(_, b)| speed > b) {
                best = Some((slot, speed));
            }
        }
        if let Some((slot, _)) = best {
            if slot != self.selected {
                self.selected = slot;
            }
        }
    }

    // --------------------------------------------- one-shot requests

    fn corz_add_waypoint(&mut self) {
        if !self.mod_menu.registry.is_enabled("waypoints") {
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        let n = self.mod_menu.config.waypoints.len();
        let name = format!("WP {}", n + 1);
        self.mod_menu.add_waypoint(
            &name,
            [p.position.x, p.position.y, p.position.z],
            self.dim.id(),
        );
    }

    fn corz_quick_friend(&mut self) {
        if !self.mod_menu.registry.is_enabled("quick_friend") {
            return;
        }
        let Some((index, _, _)) = self.mob_hit() else {
            return;
        };
        let Some(mob) = self.mobs.get(index) else {
            return;
        };
        if !mob.kind.id.ends_with("player") {
            return;
        }
        let Some(name) = mob.custom_name.as_deref() else {
            return;
        };
        let was_friend = self.mod_menu.registry.is_friend(name);
        if was_friend {
            self.mod_menu.registry.remove_friend(name);
            self.mod_menu.config.friends = self.mod_menu.registry.friends.clone();
            self.mod_menu.config.save();
            self.mod_menu.toast("Friends", &format!("Removed {name}"));
        } else {
            self.mod_menu.add_friend(name);
        }
    }
}

/// A rough tool classifier for Auto Tool: anything that speeds up mining.
fn is_tool(id: &str) -> bool {
    let id = id.trim_start_matches("minecraft:");
    id.contains("pickaxe")
        || id.contains("axe")
        || id.contains("shovel")
        || id.contains("hoe")
        || id.contains("sword")
}
