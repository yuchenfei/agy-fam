use super::{entries, validate_width, Buckets, Counts, SourceParser, SourceState};
use crate::{wal_copy::WalSnapshot, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub struct HermesParser {
    databases: Vec<PathBuf>,
    providers: BTreeSet<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct HermesState {
    routes: BTreeMap<String, BTreeMap<String, Route>>,
    buckets: Buckets,
}

#[derive(Serialize, Deserialize)]
struct Route {
    first_seen: f64,
    last_seen: f64,
    counts: Counts,
}

impl HermesParser {
    pub const SOURCE: &str = "hermes-pilot";

    pub fn new(databases: Vec<PathBuf>, providers: Vec<String>) -> Self {
        Self {
            databases,
            providers: providers.into_iter().collect(),
        }
    }

    pub fn discover(
        default_home: &Path,
        override_home: Option<&Path>,
        providers: Vec<String>,
    ) -> Result<Self> {
        let mut homes = vec![default_home.to_owned()];
        if let Some(home) = override_home {
            homes.push(home.to_owned());
        }
        homes.extend(entries(&default_home.join("profiles"))?);
        Ok(Self::new(
            homes
                .into_iter()
                .map(|home| home.join("state.db"))
                .collect(),
            providers,
        ))
    }

    fn read_routes(&self, path: &Path) -> Result<Vec<(String, String, Route)>> {
        let snapshot = WalSnapshot::open(path)?;
        let conn = snapshot.connection();
        let has_task = conn
            .prepare("PRAGMA table_info(session_model_usage)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .iter()
            .any(|column| column == "task");
        let task = if has_task { "task" } else { "''" };
        let mut statement = conn.prepare(&format!(
            "SELECT session_id, model, billing_provider, billing_base_url, billing_mode, {task}, first_seen, last_seen,
             input_tokens, cache_read_tokens, output_tokens, reasoning_tokens, api_call_count, estimated_cost_usd
             FROM session_model_usage"
        ))?;
        let mut rows = statement.query([])?;
        let mut routes = Vec::new();
        while let Some(row) = rows.next()? {
            let Some(provider) = row.get::<_, Option<String>>(2)? else {
                continue;
            };
            if !self.providers.contains(&provider) {
                continue;
            }
            let Some(model) = row.get::<_, Option<String>>(1)? else {
                continue;
            };
            if model.trim().is_empty() || model.eq_ignore_ascii_case("unknown") {
                continue;
            }
            let route = Route {
                first_seen: row.get(6)?,
                last_seen: row.get(7)?,
                counts: Counts {
                    input: row.get(8)?,
                    cached: row.get(9)?,
                    cache_write: 0,
                    output: row.get(10)?,
                    thinking: row.get(11)?,
                    requests: row.get(12)?,
                    cost: row.get(13)?,
                },
            };
            let valid_time = |timestamp: f64| (0.0..253_402_300_800.0).contains(&timestamp);
            if !route.counts.valid()
                || !valid_time(route.first_seen)
                || !valid_time(route.last_seen)
            {
                continue;
            }
            let key = serde_json::to_string(&[
                row.get::<_, String>(0)?,
                model.clone(),
                provider,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ])?;
            routes.push((key, model, route));
        }
        Ok(routes)
    }
}

impl SourceParser for HermesParser {
    fn name(&self) -> &'static str {
        Self::SOURCE
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.databases
            .iter()
            .filter(|path| path.is_file())
            .filter_map(|path| fs::canonicalize(path).ok())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn scan(&self, state: &mut SourceState, width: i64) -> Result<Vec<protocol::UsageBucketInput>> {
        validate_width(width)?;
        let mut warnings = Vec::new();
        #[cfg(unix)]
        let mut seen_files = BTreeSet::new();
        let mut rolled_back = 0;
        let mut approximate = 0;
        for path in self.paths() {
            #[cfg(unix)]
            if let Ok(Some(stamp)) = crate::wal_copy::FileStamp::read(&path) {
                if !seen_files.insert(stamp.identity) {
                    continue;
                }
            }
            let fresh = match self.read_routes(&path) {
                Ok(routes) => routes,
                Err(err) => {
                    warnings.push(format!("{}: {err}", path.display()));
                    continue;
                }
            };
            let routes = state
                .hermes
                .routes
                .entry(path.to_string_lossy().into_owned())
                .or_default();
            for (key, model, route) in fresh {
                let (delta, start) = if let Some(previous) = routes.get(&key) {
                    let Some(delta) = route.counts.diff(previous.counts) else {
                        rolled_back += 1;
                        continue;
                    };
                    if previous.counts == route.counts {
                        routes.insert(key, route);
                        continue;
                    }
                    (delta, previous.last_seen)
                } else {
                    (route.counts, route.first_seen)
                };
                let end = route.last_seen.floor() as i64;
                if protocol::bucket_floor(start.floor() as i64, width)
                    != protocol::bucket_floor(end, width)
                {
                    approximate += 1;
                }
                state.hermes.buckets.add(&model, end, width, delta)?;
                routes.insert(key, route);
            }
        }
        if rolled_back > 0 {
            warnings.push(format!(
                "{rolled_back} Hermes routes have decreasing counters"
            ));
        }
        if approximate > 0 {
            warnings.push(format!(
                "{approximate} Hermes increments span bucket boundaries"
            ));
        }
        state.diagnostics.insert(self.name().into(), warnings);
        Ok(state.hermes.buckets.for_source(self.name()))
    }
}
