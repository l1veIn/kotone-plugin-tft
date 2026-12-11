use kotone_plugin_tft::bridge;
use kotone_plugin_tft::engine::TftEngine;

#[tokio::main]
async fn main() {
    let data_dir = TftEngine::default_data_dir();
    let engine = TftEngine::new(data_dir);
    if let Err(err) = bridge::serve_stdio(engine).await {
        eprintln!("kotone-plugin-tft error: {err}");
        std::process::exit(1);
    }
}
