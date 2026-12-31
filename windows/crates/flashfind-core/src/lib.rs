pub mod calc;
pub mod config;
pub mod frecency;
pub mod index;
pub mod pinyin_match;
pub mod query;
pub mod search_history;
pub mod snapshot;

pub use calc::{eval_expression, CalcResult};
pub use config::{AppConfig, CustomAction, ThemeMode};
pub use frecency::FrecencyStore;
pub use index::{
    CompactIndex, EntryFlags, FileCategory, FileEntry, IndexStats, SearchResult, SortMode,
    NO_PARENT,
};
pub use pinyin_match::{match_name_or_pinyin, MatchOutcome};
pub use query::{
    parse_query, parse_query_with_mode, NameMatcher, ParsedQuery, QueryBranch, SizeFilter,
    TimeFilter,
};
pub use search_history::SearchHistory;
pub use snapshot::{load_snapshot, save_snapshot};
