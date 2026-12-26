//! The mouse buttons held down, and where each was pressed: on the game or on the UI over it. A
//! release belongs to where its press went, wherever the pointer is by then: a button pressed on
//! the game and let go of over a menu is still down for the game until it is told (the next click
//! did nothing). Used by the desktop window (`app.rs`) and the clients' screen (`ClientScreen`).

use crate::shell::Button;

/// Where a button was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressedOn {
    Game,
    Ui,
}

/// Each button apart: a second one pressed meanwhile must not lose the first one's release.
#[derive(Debug, Default)]
pub struct HeldButtons([Option<PressedOn>; 3]);

impl HeldButtons {
    const ALL: [Button; 3] = [Button::Left, Button::Right, Button::Middle];

    fn slot(&mut self, button: Button) -> &mut Option<PressedOn> {
        &mut self.0[match button {
            Button::Left => 0,
            Button::Right => 1,
            Button::Middle => 2,
        }]
    }

    pub fn press(&mut self, button: Button, on: PressedOn) {
        *self.slot(button) = Some(on);
    }

    /// `button` was let go of: where it had been pressed, if its press was seen.
    pub fn release(&mut self, button: Button) -> Option<PressedOn> {
        self.slot(button).take()
    }

    /// Forgets every button. -> the ones the game has down, which it is to be told of.
    #[must_use]
    pub fn release_all(&mut self) -> Vec<Button> {
        let held = std::mem::take(&mut self.0);
        Self::ALL
            .into_iter()
            .zip(held)
            .filter(|(_, on)| *on == Some(PressedOn::Game))
            .map(|(button, _)| button)
            .collect()
    }

    /// Whose the mouse's moves are while a button is held: the game's if it has one down (it may be
    /// dragging something), else the UI's. None with no button held.
    #[must_use]
    pub fn moves_go_to(&self) -> Option<PressedOn> {
        let held = |on| self.0.contains(&Some(on));
        [PressedOn::Game, PressedOn::Ui].into_iter().find(|on| held(*on))
    }
}

#[cfg(test)]
mod tests {
    use super::{HeldButtons, PressedOn};
    use crate::shell::Button;

    #[test]
    fn a_release_belongs_to_where_its_press_went() {
        let mut held = HeldButtons::default();
        assert_eq!(held.release(Button::Left), None);
        held.press(Button::Left, PressedOn::Game);
        assert_eq!(held.release(Button::Left), Some(PressedOn::Game));
        // Told once.
        assert_eq!(held.release(Button::Left), None);
        // A release that never came, then a press on the UI: that one's release is the UI's.
        held.press(Button::Left, PressedOn::Game);
        held.press(Button::Left, PressedOn::Ui);
        assert_eq!(held.release(Button::Left), Some(PressedOn::Ui));
    }

    #[test]
    fn a_second_button_does_not_lose_the_first_ones_release() {
        let mut held = HeldButtons::default();
        held.press(Button::Left, PressedOn::Game);
        held.press(Button::Right, PressedOn::Ui);
        assert_eq!(held.release(Button::Left), Some(PressedOn::Game));
        assert_eq!(held.release(Button::Right), Some(PressedOn::Ui));
    }

    #[test]
    fn moves_follow_the_button_held() {
        let mut held = HeldButtons::default();
        assert_eq!(held.moves_go_to(), None);
        held.press(Button::Right, PressedOn::Ui);
        assert_eq!(held.moves_go_to(), Some(PressedOn::Ui));
        held.press(Button::Left, PressedOn::Game);
        assert_eq!(held.moves_go_to(), Some(PressedOn::Game));
    }

    #[test]
    fn only_the_games_buttons_are_let_go_of_in_the_game() {
        let mut held = HeldButtons::default();
        held.press(Button::Middle, PressedOn::Game);
        held.press(Button::Right, PressedOn::Ui);
        held.press(Button::Left, PressedOn::Game);
        assert_eq!(held.release_all(), [Button::Left, Button::Middle]);
        assert_eq!(held.moves_go_to(), None);
        assert!(held.release_all().is_empty());
    }
}
