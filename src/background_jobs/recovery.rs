//! Restart records uncertainty; no command is ever replayed or adopted.
use super::*;
use crate::session::{
    catalog::JobPhase, header::SessionHeader, projection::ProjectionUnit,
    use_cases::query::QueryReader,
};
impl JobRegistry {
    pub(crate) fn recover(&self) -> Result<(), JobError> {
        #[cfg(test)]
        crate::test_support::execution_observation::record("jobs.recover");
        let recent = project_jobs(
            &self.sessions.query_reader(),
            &self.project,
            &self.scope,
            self.capacity.storage_root(),
            true,
            |key, row| {
                if row.finished_at.is_none() {
                    row.state = "interrupted".into();
                    row.reference.last_observation = "interrupted".into();
                    row.finished_at = Some(now());
                    row.notification_id = Some(format!("job:{}:settled", row.id));
                    row.observation =
                        Some(json!({"execution_outcome":"unknown","reason":"host_restarted"}));
                    self.sessions
                        .commit_background(key, &[record::event(row, JobPhase::Settled)])
                        .map_err(failed)?;
                }
                Ok(())
            },
        )?;
        for row in recent {
            let _ = self.restore_entry(row);
        } // Retained output is a bounded, disposable cache.
        Ok(())
    }
}

pub(crate) fn read_unmounted_jobs(
    reader: &QueryReader,
    project: &ProjectKey,
    capacity: &JobCapacity,
) -> Result<Vec<JobView>, JobError> {
    project_jobs(
        reader,
        project,
        &capacity.scope(project),
        capacity.storage_root(),
        false,
        |_, row| {
            if row.finished_at.is_none() {
                // The old process cannot be observed without a live registry.
                row.state = "interrupted".into();
            }
            Ok(())
        },
    )
}

fn project_jobs(
    reader: &QueryReader,
    project: &ProjectKey,
    scope: &str,
    storage_root: &std::path::Path,
    persist_cache: bool,
    mut observe: impl FnMut(&SessionKey, &mut JobView) -> Result<(), JobError>,
) -> Result<Vec<JobView>, JobError> {
    let snapshots = reader.list(project).map_err(failed)?;
    let cached = cache::load(storage_root, &project.bucket);
    let mut eligible = Vec::new();
    let mut misses = Vec::new();
    for (key, header, revision) in snapshots {
        if header.version != crate::session::compat::SESSION_FORMAT_VERSION
            || header.origin.is_some()
            || header.parent_session.is_some()
        {
            continue;
        }
        let hit = cached.get(&key, &header, &revision).map(ToOwned::to_owned);
        let slot = eligible.len();
        if hit.is_none() {
            misses.push((slot, key.clone()));
        }
        eligible.push((key, header, revision, hit));
    }
    let had_misses = !misses.is_empty();
    for (slot, scanned_header, scanned_revision, rows) in scan_missed_sessions(reader, &misses)? {
        eligible[slot].1 = scanned_header;
        eligible[slot].2 = scanned_revision;
        eligible[slot].3 = Some(rows);
    }

    let expected_project = project.header_cwd.as_deref().unwrap_or("");
    let mut next_cache = cache::JobsCache::default();
    let mut cache_dirty = had_misses || cached.len() != eligible.len();
    let mut recent = Vec::new();
    for (key, header, revision, rows) in eligible {
        let mut rows = rows.unwrap_or_default();
        let mut settled = false;
        for row in &mut rows {
            // Seeded/copied facts retain their original identity; they never
            // grant this session ownership of another session's process.
            if row.project != expected_project
                || row.session != key.id.as_str()
                || row.reference.scope != scope
            {
                continue;
            }
            let unfinished = row.finished_at.is_none();
            observe(&key, row)?;
            settled |= unfinished && persist_cache;
            recent.push(row.clone());
            recent.sort_by_key(|r| std::cmp::Reverse((r.finished_at, r.started_at)));
            recent.truncate(64);
        }
        if persist_cache {
            record_cache_entry(
                reader,
                &mut next_cache,
                &key,
                &header,
                revision,
                rows,
                settled,
            );
            cache_dirty |= settled;
        }
    }
    if persist_cache && cache_dirty {
        let _ = cache::save(storage_root, &project.bucket, &next_cache);
    }
    Ok(recent)
}

fn record_cache_entry(
    reader: &QueryReader,
    cache: &mut cache::JobsCache,
    key: &SessionKey,
    header: &SessionHeader,
    revision: String,
    rows: Vec<JobView>,
    settled: bool,
) {
    // 刚写回中断终态事件的会话必须绑定落盘后的最新 LogRevision，绝不缓存旧修订号或未完结项。
    if rows.iter().any(|row| row.finished_at.is_none()) {
        return;
    }
    let effective = if settled {
        reader.revision(key).ok()
    } else {
        Some(revision)
    };
    if let Some(revision) = effective {
        cache.insert(key, header, revision, rows);
    }
}

/// 单会话补扫结果：槽位、会话头、修订号与作业视图。
type ScanOutcome = (usize, SessionHeader, String, Vec<JobView>);

fn scan_missed_sessions(
    reader: &QueryReader,
    misses: &[(usize, SessionKey)],
) -> Result<Vec<ScanOutcome>, JobError> {
    if misses.is_empty() {
        return Ok(Vec::new());
    }
    if misses.len() == 1 {
        let (slot, key) = &misses[0];
        let (header, revision, rows) = scan_one_session(reader, key)?;
        return Ok(vec![(*slot, header, revision, rows)]);
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
        .min(misses.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Mutex<Vec<ScanOutcome>> = Mutex::new(Vec::with_capacity(misses.len()));
    let first_error: Mutex<Option<JobError>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if first_error.lock().unwrap().is_some() {
                        return;
                    }
                    let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((slot, key)) = misses.get(idx) else {
                        return;
                    };
                    match scan_one_session(reader, key) {
                        Ok((header, revision, rows)) => {
                            results
                                .lock()
                                .unwrap()
                                .push((*slot, header, revision, rows));
                        }
                        Err(error) => {
                            let mut err = first_error.lock().unwrap();
                            if err.is_none() {
                                *err = Some(error);
                            }
                            return;
                        }
                    }
                }
            });
        }
    });
    if let Some(error) = first_error.into_inner().unwrap() {
        return Err(error);
    }
    Ok(results.into_inner().unwrap())
}

fn scan_one_session(
    reader: &QueryReader,
    key: &SessionKey,
) -> Result<(SessionHeader, String, Vec<JobView>), JobError> {
    let mut unit = projection::JobUnit::default();
    let (header, revision) = reader
        .visit_job_events(key, &mut |event| unit.fold(event))
        .map_err(failed)?;
    Ok((header, revision, unit.rows()))
}

fn failed(error: impl ToString) -> JobError {
    JobError::new("persistence_failed").detail(error)
}

#[cfg(test)]
impl JobRegistry {
    pub(crate) fn seed_registered_for_test(&self, id: &SessionId) -> String {
        self.bind(id.clone());
        let entry = self.prepare_entry("never launched".into(), id).unwrap();
        self.persist(&entry, JobPhase::Registered).unwrap();
        self.unbind();
        entry.view().id.clone()
    }
}
