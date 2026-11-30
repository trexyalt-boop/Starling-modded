use super::*;

impl Game<'_> {
    /// Send one selected attack with the same prediction and charge bookkeeping as vanilla.
    pub(in crate::game) fn remote_attack_entity(&mut self, id: i32, distance: f64) -> bool {
        if let Some(index) = self.mobs.iter().position(|mob| mob.id as i32 == id) {
            if !self.held_range_allows(distance) {
                return false;
            }
            self.send(S::Attack(play::Attack { id }));
            let kind = format!(
                "minecraft:{}",
                self.mobs[index].kind.id.trim_start_matches("minecraft:")
            );
            self.remote_sweep_event(&kind, true);
            self.pvp_attacked(id, distance);
            self.remote_player_attack(index);
        } else {
            self.send(S::Attack(play::Attack { id }));
            if let Some(projectile) = self
                .creatures
                .projectiles
                .iter()
                .find(|p| p.id as i32 == id)
            {
                if !crate::game::deflect::redirectable(projectile) {
                    self.remote_sweep_event("minecraft:shulker_bullet", false);
                }
            } else if let Some((kind, living)) = self.remote_attacked_object(id) {
                self.remote_sweep_event(&kind, living);
            }
        }
        // The Corz combat bookkeeping: W-tap and Hit Select open their windows
        // for a manual remote hit too (the bots note their own in
        // `mod_attack_mob`).
        self.mod_menu.combat.note_attack(&self.mod_menu.registry);
        self.reset_attack_strength();
        true
    }

    /// The Corz modules' remote attack on a mob: the server's attack with the
    /// hand swing and Punch when not silent, and neither when silent.
    pub(in crate::game) fn remote_attack_mob(&mut self, mob: usize, silent: bool) {
        if mob >= self.mobs.len() {
            return;
        }
        let id = self.mobs[mob].id as i32;
        // The eye-to-hitbox distance `held_range_allows` checks, as the
        // interact packet's own.
        let distance = match self.eye_position() {
            Some(eye) => self.mobs[mob]
                .bounds()
                .distance_squared_to_point(Vec3::new(eye[0], eye[1], eye[2]))
                .sqrt(),
            None => 0.0,
        };
        if !self.remote_attack_entity(id, distance) {
            return;
        }
        if !silent {
            self.swing_arm();
            self.send(S::Punch(horizon_protocol::packets::Empty));
        }
    }
}
