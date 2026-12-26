//! The autopilot's report: before/after previews rendered by darktable-cli ([`previews`]) and one
//! self-contained HTML page ([`html`]) built from the run's outcomes (`decisions.json`), and the
//! leave-one-out evaluation's page ([`evaluation`]).

pub mod evaluation;
pub mod html;
pub mod learn;
pub mod mimic;
pub mod previews;
pub mod relearn;

pub use evaluation::{EVALUATION_FILE, EVALUATION_REPORT, Evaluation, render_evaluation};
pub use html::{REPORT_FILE, ReportInput, render_html};
pub use previews::{PREVIEW_EDGE, PREVIEWS_DIR, preview_paths, render_previews};
