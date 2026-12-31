include!("../prelude.rs");
// doc: 42921f08 class Settings {
// `defer` after a loan is a guard's Drop.
struct Settings { currency: Str }
struct ConfigFile { settings: Settings, saved: Str }
impl ConfigFile { fn save(&mut self) { self.saved = self.settings.currency; } }
struct Editing<'a>(&'a mut ConfigFile);
impl<'a> std::ops::Deref for Editing<'a> { type Target = Settings; fn deref(&self) -> &Settings { &self.0.settings } }
impl<'a> std::ops::DerefMut for Editing<'a> { fn deref_mut(&mut self) -> &mut Settings { &mut self.0.settings } }
impl<'a> Drop for Editing<'a> { fn drop(&mut self) { self.0.save(); } }
fn edit(file: &mut ConfigFile) -> Editing<'_> { Editing(file) }
fn f() {
    let mut file = ConfigFile { settings: Settings { currency: "USD" }, saved: "USD" };
    let mut settings = edit(&mut file);
    settings.currency = "EUR";
    print(&settings.currency);
    drop(settings);
    print(&file.saved);
}
