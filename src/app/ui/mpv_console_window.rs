use {
    crate::{app::core::Core, ipc::property::LavfiComplex, logln},
    egui_sf2g::egui,
};

#[derive(Default)]
pub struct MpvConsoleWindow {
    pub open: bool,
    cmd_buf: String,
}

const HELP: &str = "\
ctrl+enter to run command
Help:
    lavfi <str> - Set lavfi-complex filter
";

impl MpvConsoleWindow {
    pub(crate) fn update(&mut self, core: &mut Core, ctx: &egui::Context) {
        egui::Window::new("🖳 Mpv console")
            .open(&mut self.open)
            .show(ctx, |ui| {
                ui.label(HELP);
                ui.code_editor(&mut self.cmd_buf);
                if ctx.input(|inp| inp.key_pressed(egui::Key::Enter) && inp.modifiers.ctrl) {
                    if let Some((cmd, args)) = self.cmd_buf.split_once(|c: char| c.is_whitespace())
                    {
                        match cmd {
                            "lavfi" => {
                                core.mpv_handler
                                    .ipc(|ipc| ipc.set_property::<LavfiComplex>(args.into()));
                            }
                            _ => logln!("Unknown command: {cmd}"),
                        }
                    } else {
                        logln!("Need at least one argument. I'm too lazy to make a proper parser.");
                    }
                }
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.code(crate::app::LOG.lock().unwrap().as_str());
                    });
            });
    }
}
