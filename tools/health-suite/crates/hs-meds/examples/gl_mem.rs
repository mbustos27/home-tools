//! Measures memory: open a window, close it after 2 s, open again, close, then wait. Watch with Get-Process.
use eframe::egui;
struct A(std::time::Instant);
impl eframe::App for A {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| ui.label("probe"));
        if self.0.elapsed().as_secs() >= 2 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}
fn main() {
    for i in 0..2 {
        eframe::run_native("probe", eframe::NativeOptions::default(), Box::new(|_| Ok(Box::new(A(std::time::Instant::now()))))).unwrap();
        println!("closed {i}");
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    println!("idle");
    std::thread::sleep(std::time::Duration::from_secs(30));
}
