include!("../prelude.rs");
// doc: d0bf042a class Settings {
// The clause names only `settings`, so only `settings` is borrowed for 'a.
struct Settings { currency: Str }
struct Editing<'a> { settings: &'a mut Settings, saved: &'a mut Str }
impl<'a> Drop for Editing<'a> { fn drop(&mut self) { *self.saved = self.settings.currency; } }
fn edit<'a>(settings: &'a mut Settings, saved: &mut Str) -> Editing<'a> {
    Editing { settings, saved } //~ ERR E0621 ELSE panic!()
}
