//! Ported from MPXJ: src/main/java/org/mpxj/primavera/TableProjectReader.java,
//! TableContextReader.java and XmlProjectReader.java (the parts that map P6
//! data onto the MPP-shaped object model). Copyright (c) Packwood Software,
//! Jon Iles. Licensed under the GNU Lesser General Public License, version
//! 2.1 or later.
//!
//! Assembles a [`Project`] from the format-neutral [`P6Data`] produced by
//! the XER and PMXML parsers.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use super::float::{bounded_ranges, MAX_SEPARATE_RANGES};
use super::*;
use crate::error::{corrupt, MppError, MppResult};
use crate::id_map::{id_map, id_set};
use crate::model::{
    Assignment, Baseline, BaselineSource, Calendar, CalendarException, DayHours, ExternalDirection,
    ExternalLink, OtherProject, PercentCompleteType, Project, ProjectProperties, Relation,
    Resource, Task, TaskMode, TimeRange,
};
use crate::reader::depth::{charge_wbs_text, TextBudget, MAX_OUTLINE_DEPTH};
use crate::util::sort_dedup_keep_last;

pub(crate) fn build_project(mut data: P6Data) -> MppResult<Project> {
    let mut unread = std::mem::take(&mut data.unread);
    let mut rows = data.activity_rows.take();
    let activities: Vec<ActivityKey> = match &mut rows {
        Some(rows) => std::mem::take(&mut rows.keys),
        None => activity_keys(&data.activities),
    };
    // The whole of an activity. A row is read each time.
    let mut activity = |key: &ActivityKey| match &mut rows {
        Some(rows) => Cow::Owned(rows.read(key)),
        None => Cow::Borrowed(&data.activities[key.index]),
    };
    // An export can contain several projects: the exported ones plus any
    // they have cross-project relations into. This returns the first
    // exported project (its export flag is set) that has activities. When
    // none has, it is the first exported project, or the first of all if
    // none is flagged. That fallback is the whole rule in MPXJ's
    // single-project `read()`, which can so return a project with no
    // activities while another in the file has them. The others are listed in
    // `Project::other_projects`, and relations with them in
    // `Project::external_links`.
    let exported = || data.projects.iter().filter(|p| p.export_flag);
    let mut with_activities: HashSet<Option<i32>> = HashSet::new();
    let mut last = None;
    for a in &activities {
        // Activities of one project are mostly next to each other.
        if last != Some(a.proj_id) {
            last = Some(a.proj_id);
            with_activities.insert(a.proj_id);
        }
    }
    // An activity or project without a project id goes with any, as below.
    let has_activities = |p: &&P6Project| {
        with_activities.contains(&p.proj_id)
            || with_activities.contains(&None)
            || (p.proj_id.is_none() && !with_activities.is_empty())
    };
    let project = exported()
        .find(has_activities)
        .or_else(|| exported().next())
        .or_else(|| data.projects.first())
        .ok_or_else(|| corrupt("P6 file contains no project rows"))?;
    let proj_id = project.proj_id;

    let calendars: Vec<Calendar> = data.calendars.iter().map(build_calendar).collect();

    let default_calendar = project
        .clndr_id
        .and_then(|id| data.calendars.iter().find(|c| c.clndr_id == id))
        .or_else(|| data.calendars.iter().find(|c| c.is_default));

    let periods = calendar_period_minutes(
        [
            data.hours_per_day,
            data.hours_per_week,
            data.hours_per_month,
        ],
        default_calendar,
    );
    let (minutes_per_day, minutes_per_week, days_per_month) = periods;
    let quick_calendars = quick_calendars(&data.calendars);
    let task_calendars = TaskCalendars::new(
        &quick_calendars,
        default_calendar,
        periods,
        data.ignore_calendar_periods,
    );
    let text = TextBudget::for_file(data.file_len);

    let mut properties = ProjectProperties {
        guid: project.guid,
        status_date: project.last_recalc_date,
        start_date: project.plan_start_date,
        finish_date: project.scd_end_date,
        minutes_per_day,
        minutes_per_week,
        days_per_month,
        currency_symbol: owned(&data.currency_symbol),
        currency_code: owned(&data.currency_code),
        currency_digits: data.currency_digits.unwrap_or(2),
        // XER carries no week-start setting; 1 (Sunday) matches the MPP
        // default used when the Props value is absent.
        week_start_day: data.week_start_day.unwrap_or(1),
        default_calendar_name: default_calendar.and_then(|c| owned(&c.name)),
        honor_constraints: true,
        title: owned(&project.short_name),
        // P6's critical threshold is stored in hours; the model field is
        // whole days (MS Project semantics). Round to the nearest day.
        critical_slack_limit_days: project
            .critical_drtn_hr_cnt
            .map(|h| (h / (minutes_per_day as f64 / 60.0)).round() as i32)
            .unwrap_or(0),
        must_finish_by: project.plan_end_date,
        progress_mode: project.progress_mode,
        lag_calendar: project.lag_calendar,
        start_to_start_lag_from: project.start_to_start_lag_from,
        ..ProjectProperties::default()
    };

    // The project's current baseline, if the file has it. Without one the
    // planned dates stand in, as P6 does when a project has no baseline.
    let baseline = project.baseline_id.and_then(|id| {
        let found = data.baselines.iter().find(|b| b.object_id == Some(id));
        found.map(|b| BaselineValues::new(b, &task_calendars))
    });
    if data.baselines.len() > usize::from(baseline.is_some()) {
        let others = data.baselines.len() - usize::from(baseline.is_some());
        unread.add("other baselines", others);
    }

    // ---- WBS hierarchy -------------------------------------------------
    // The project's WBS code separator in full, as MPXJ uses it (P6 allows
    // two characters), or "." when it is missing or empty. Its length counts
    // towards the WBS text limit.
    let wbs_separator = project
        .wbs_code_separator
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(".");

    let wbs_rows: Vec<&P6Wbs> = data
        .wbs
        .iter()
        .filter(|w| proj_id.is_none() || w.proj_id == proj_id || w.proj_id.is_none())
        .collect();
    let wbs_ids: IdSet = wbs_rows.iter().map(|w| w.wbs_id).collect();

    let mut clash = ClashMap::with_capacity(wbs_rows.len() + activities.len());
    for w in &wbs_rows {
        clash.add(w.wbs_id);
    }

    // Children of each WBS node, ordered by sequence number (MPXJ receives
    // XER WBS rows pre-sorted and sorts PMXML rows with a comparator that
    // is also seq_num based).
    let mut wbs_children: HashMap<Option<i32>, Vec<&P6Wbs>> = HashMap::new();
    for w in &wbs_rows {
        let parent = w.parent_wbs_id.filter(|p| wbs_ids.contains(p));
        wbs_children.entry(parent).or_default().push(w);
    }
    for children in wbs_children.values_mut() {
        children.sort_by_key(|w| (w.seq_num.unwrap_or(i32::MAX), w.wbs_id));
    }

    // Activities of the chosen project, grouped by parent WBS. Activity IDs
    // that collide with WBS IDs are remapped here, in file order like MPXJ,
    // and the mapping is kept for predecessor / assignment foreign keys.
    let mut activity_uid: IdMap<i32> = id_map(activities.len());
    let mut activity_children: IdMap<Vec<&ActivityKey>> = id_map(wbs_rows.len());
    let mut orphan_activities: Vec<&ActivityKey> = Vec::new();
    for a in &activities {
        if proj_id.is_some() && a.proj_id != proj_id && a.proj_id.is_some() {
            continue;
        }
        activity_uid.insert(a.task_id, clash.add(a.task_id));
        match a.wbs_id.filter(|w| wbs_ids.contains(w)) {
            Some(wbs_id) => activity_children.entry(wbs_id).or_default().push(a),
            None => orphan_activities.push(a),
        }
    }
    let activity_order = |a: &&ActivityKey, b: &&ActivityKey| {
        // MPXJ's ActivitySorter orders sibling activities by Activity ID
        // using an alphanumeric comparator, so "A9" sorts before "A10"
        // (plain string order would put "A10" first).
        natural_cmp(
            a.task_code.as_deref().unwrap_or(""),
            b.task_code.as_deref().unwrap_or(""),
        )
        .then(a.task_id.cmp(&b.task_id))
    };
    for children in activity_children.values_mut() {
        children.sort_by(activity_order);
    }
    orphan_activities.sort_by(activity_order);

    // Longest-path projects mark criticality with the driving-path flag.
    // MPXJ forces `critical` to false here (it has no per-task longest
    // path data in its generic model at read time); this port instead uses
    // P6's own driving-path flag, which is what the P6 UI highlights.
    let context = ActivityContext {
        longest_path: project.critical_path_type_is_longest_path,
        critical_limit_hours: project.critical_drtn_hr_cnt.unwrap_or(0.0),
        calendars: &task_calendars,
        data_date: project.last_recalc_date,
        baseline: baseline.as_ref(),
    };

    // Depth-first walk: emit WBS summary tasks and their activities in
    // outline order, assigning sequential IDs and outline levels exactly
    // like MPXJ's updateStructure(), as an iterative walk. Each WBS path
    // is built once, from its parent's.
    // Every row becomes one task at most.
    let most = wbs_rows.len() + activity_uid.len();
    let mut tasks: Vec<Task> = Vec::with_capacity(most);
    // What each task adds to the WBS row above it. WBS rows are filled in
    // from the tasks below them.
    let mut progress: Vec<Progress> = Vec::with_capacity(most);

    struct Frame<'a> {
        children: std::slice::Iter<'a, &'a P6Wbs<'a>>,
        uid: Option<i32>,
        level: i32,
        path: String,
    }
    // WBS ids already walked: what is filed under an id is emitted once.
    // `wbs_text` is the total length of the WBS codes handed out so far.
    let mut wbs_text = 0usize;
    let mut expanded = id_set(wbs_rows.len());
    let mut stack = vec![Frame {
        children: wbs_children
            .get(&None)
            .map(|c| c.iter())
            .unwrap_or_default(),
        uid: None,
        level: 1,
        path: String::new(),
    }];
    while let Some(frame) = stack.last_mut() {
        let Some(w) = frame.children.next() else {
            stack.pop();
            continue;
        };
        let (parent_uid, level) = (frame.uid, frame.level);
        // Refuse a hierarchy deeper than the outline limit, counting the
        // level of this WBS and, if it has any, of its activities.
        let has_activities = activity_children
            .get(&w.wbs_id)
            .is_some_and(|a| !a.is_empty());
        let deepest = level as usize + usize::from(has_activities);
        if deepest > MAX_OUTLINE_DEPTH {
            return Err(MppError::NestingTooDeep {
                context: "P6 WBS hierarchy",
                limit: MAX_OUTLINE_DEPTH,
            });
        }
        let short_name = w.short_name.as_deref().unwrap_or("");
        let path_len = if frame.path.is_empty() {
            short_name.len()
        } else {
            frame.path.len() + wbs_separator.len() + short_name.len()
        };
        charge_wbs_text(&mut wbs_text, path_len, "WBS codes")?;
        let path = if frame.path.is_empty() {
            short_name.to_string()
        } else {
            format!("{}{wbs_separator}{short_name}", frame.path)
        };
        let uid = w.wbs_id;
        tasks.push(new_wbs_task(w, uid, parent_uid, level, &path));
        progress.push(Progress::default());
        if !expanded.insert(w.wbs_id) {
            continue;
        }

        for a in activity_children
            .get(&w.wbs_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            charge_wbs_text(&mut wbs_text, path.len(), "WBS codes")?;
            let auid = activity_uid[&a.task_id];
            let a = activity(a);
            progress.push(Progress::of(&a, &task_calendars));
            tasks.push(new_activity_task(
                &a,
                auid,
                Some(uid),
                level + 1,
                &path,
                &context,
            ));
        }

        if let Some(children) = wbs_children.get(&Some(w.wbs_id)) {
            stack.push(Frame {
                children: children.iter(),
                uid: Some(uid),
                level: level + 1,
                path,
            });
        }
    }

    // Activities with no resolvable WBS parent land at the top level,
    // mirroring MPXJ's `m_project.addTask()` fallback.
    for a in &orphan_activities {
        let auid = activity_uid[&a.task_id];
        let a = activity(a);
        progress.push(Progress::of(&a, &task_calendars));
        tasks.push(new_activity_task(&a, auid, None, 1, "", &context));
    }

    // Sequential IDs in outline order, 0-based to match the MPP14 reader's
    // row numbering (where MS Project's project-summary row takes ID 0):
    // the root WBS plays that row's role in a P6 file.
    for (idx, task) in tasks.iter_mut().enumerate() {
        task.id = idx as i32;
    }

    // The project short name is a code like "PROJ-1"; the display name
    // lives on the sole root WBS row, matching MPXJ's late name fix-up.
    let root_count = tasks.iter().filter(|t| t.outline_level == 1).count();
    if root_count == 1 {
        if let Some(root) = tasks.first().filter(|t| t.summary) {
            if let Some(name) = &root.name {
                properties.title = Some(name.clone());
            }
        }
    }

    let task_index: IdMap<usize> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.unique_id, i))
        .collect();

    // Room for each task's predecessors, which most have one or two of.
    let mut predecessors = vec![0u32; tasks.len()];
    let task_of = |id: i32| task_index.get(activity_uid.get(&id)?).copied();
    for r in &data.relations {
        if let (Some(task), true) = (
            task_of(r.task_id),
            activity_uid.contains_key(&r.pred_task_id),
        ) {
            predecessors[task] += 1;
        }
    }
    for (task, count) in tasks.iter_mut().zip(predecessors) {
        task.predecessors.reserve_exact(count as usize);
    }

    // ---- Relations -----------------------------------------------------
    let mut synthetic_relation_id = 1;
    let mut external_links = ExternalLinks::new(&data, &activities, proj_id, &text);
    for r in &data.relations {
        let pred = activity_uid.get(&r.pred_task_id).copied();
        let succ = activity_uid.get(&r.task_id).copied();
        let (pred, succ) = match (pred, succ) {
            (Some(pred), Some(succ)) => (pred, succ),
            // Between two other projects.
            (None, None) => continue,
            // One end is in another project, which MPXJ calls an external
            // relation (`ExternalRelation`).
            (Some(task), None) => {
                external_links.add(&mut unread, r, task, ExternalDirection::Successor)?;
                continue;
            }
            (None, Some(task)) => {
                external_links.add(&mut unread, r, task, ExternalDirection::Predecessor)?;
                continue;
            }
        };
        let unique_id = r.task_pred_id.unwrap_or_else(|| {
            let id = synthetic_relation_id;
            synthetic_relation_id += 1;
            id
        });
        let relation = Relation {
            unique_id,
            predecessor_task_unique_id: pred,
            successor_task_unique_id: succ,
            relation_type: r.relation_type,
            lag: hours(r.lag_hr_cnt.unwrap_or(0.0)),
        };
        if let Some(&idx) = task_index.get(&succ) {
            tasks[idx].predecessors.push(relation);
        }
    }

    // ---- Resources -----------------------------------------------------
    let resources: Vec<Resource> = data
        .resources
        .iter()
        .enumerate()
        .map(|(idx, r)| Resource {
            unique_id: r.rsrc_id,
            id: idx as i32 + 1,
            name: owned(&r.name),
            initials: owned(&r.short_name),
            group: None,
            email_address: owned(&r.email_addr),
            resource_type: r.resource_type,
            standard_rate_per_hour: r.cost_per_qty.unwrap_or(0.0),
            overtime_rate_per_hour: 0.0,
            // Stored as a fraction of an hour per hour; the model uses MS
            // Project's percentage convention (100.0 == one full unit).
            max_units: r.max_qty_per_hr.map(|q| q * 100.0).unwrap_or(100.0),
            cost: None,
            work: None,
            calendar_unique_id: r.clndr_id,
        })
        .collect();

    // ---- Assignments ---------------------------------------------------
    let mut assignments: Vec<Assignment> = Vec::with_capacity(data.assignments.len());
    for a in &data.assignments {
        let Some(&task_uid) = activity_uid.get(&a.task_id) else {
            continue;
        };
        let actual_work_hours = sum_options(&[a.act_reg_qty, a.act_ot_qty]);
        let work_hours = sum_options(&[actual_work_hours, a.remain_qty]);
        let actual_cost = sum_options(&[a.act_reg_cost, a.act_ot_cost]);
        let cost = sum_options(&[actual_cost, a.remain_cost]);
        assignments.push(Assignment {
            unique_id: a.taskrsrc_id,
            task_unique_id: task_uid,
            resource_unique_id: a.rsrc_id,
            start: a.act_start_date.or(a.restart_date).or(a.target_start_date),
            finish: a.act_end_date.or(a.reend_date).or(a.target_end_date),
            work: work_hours.map(hours),
            actual_work: actual_work_hours.map(hours),
            units: a.target_qty_per_hr.map(|q| q * 100.0).unwrap_or(100.0),
            cost,
            actual_cost,
        });
    }

    // ---- Cost / baseline-cost rollup to activities ---------------------
    // The XER TASK table carries no cost columns and P6 omits most cost
    // totals from PMXML activities, so like MPXJ (`RollupHelper`) costs are
    // rolled up from resource assignments.
    let mut task_cost: IdMap<(f64, f64, f64)> = IdMap::default();
    for (a, src) in assignments.iter().zip(data.assignments.iter()) {
        let entry = task_cost.entry(a.task_unique_id).or_default();
        entry.0 += a.cost.unwrap_or(0.0);
        entry.1 += a.actual_cost.unwrap_or(0.0);
        entry.2 += src.target_cost.unwrap_or(0.0);
    }
    for task in &mut tasks {
        if let Some(&(cost, actual, target)) = task_cost.get(&task.unique_id) {
            task.cost = Some(cost);
            task.actual_cost = Some(actual);
            // Keep the baseline coherent: no planned cost on a task whose
            // baseline is otherwise absent (see the presence gate above).
            if task.baseline.start.is_some()
                || task.baseline.finish.is_some()
                || task.baseline.duration.is_some()
            {
                if baseline.is_some() {
                    continue; // has the baseline's own cost
                }
                task.baseline.cost = Some(target);
            }
        }
    }

    // ---- Summary rollup ------------------------------------------------
    // MPXJ leaves P6 WBS rows without dates/durations (its consumers
    // compute them on demand). This model is plain data, so summary rows
    // are populated here: dates as min/max over descendants, work/cost as
    // sums, percent complete as P6 defines it for WBS rows.
    rollup_summaries(&mut tasks, &progress, &task_calendars);

    // Summary durations: MS Project stores a scheduler-computed duration
    // on every summary row; P6 stores none, so measure working time
    // between the rolled-up start and finish on the default calendar,
    // clipping the first and last day to the actual start/finish times so
    // partial days count fractionally, as MS Project's scheduler does.
    if let Some(cal) = default_calendar {
        let cal = CalendarHours::new(cal);
        for task in tasks.iter_mut().filter(|t| t.summary) {
            if task.duration.is_none() {
                if let (Some(start), Some(finish)) = (task.start, task.finish) {
                    task.duration = Some(hours(working_hours_between(&cal, start, finish)));
                }
            }
        }
    }

    // Project start/finish fall back to the task span when the project row
    // didn't carry them.
    if properties.start_date.is_none() {
        properties.start_date = tasks.iter().filter_map(|t| t.start).min();
    }
    if properties.finish_date.is_none() {
        properties.finish_date = tasks.iter().filter_map(|t| t.finish).max();
    }

    let has_baseline = |t: &Task| t.baseline.start.is_some() || t.baseline.finish.is_some();
    if tasks.iter().any(has_baseline) {
        properties.baseline_source = Some(if baseline.is_some() {
            BaselineSource::BaselineProject
        } else {
            BaselineSource::PlannedDates
        });
    }

    if let Some(rows) = rows {
        rows.count_unread_dates(&activities, &mut unread);
    }

    Ok(Project {
        properties,
        calendars,
        tasks,
        resources,
        assignments,
        other_projects: other_projects(&data, &activities, project, &text)?,
        external_links: external_links.links,
        unread: unread.into_list(),
    })
}

fn activity_keys<'a>(activities: &'a [P6Activity]) -> Vec<ActivityKey<'a>> {
    let key = |(index, a): (usize, &'a P6Activity)| ActivityKey {
        task_id: a.task_id,
        proj_id: a.proj_id,
        wbs_id: a.wbs_id,
        task_code: a.task_code.as_deref().map(Cow::Borrowed),
        index,
    };
    activities.iter().enumerate().map(key).collect()
}

/// The projects in the file other than `opened`, with their names and how
/// many of their activities are in the file. Rows with one object ID share a
/// root WBS name, so the text is counted.
fn other_projects(
    data: &P6Data,
    keys: &[ActivityKey],
    opened: &P6Project,
    text: &TextBudget,
) -> MppResult<Vec<OtherProject>> {
    if data.projects.len() < 2 {
        return Ok(Vec::new());
    }
    let mut activities: HashMap<Option<i32>, usize> = HashMap::new();
    for a in keys {
        *activities.entry(a.proj_id).or_default() += 1;
    }
    // XER keeps a project's name on its root WBS, the one whose parent is
    // not in the project.
    let wbs: HashSet<(Option<i32>, i32)> = data.wbs.iter().map(|w| (w.proj_id, w.wbs_id)).collect();
    let mut root_names: HashMap<Option<i32>, &str> = HashMap::new();
    for w in &data.wbs {
        let is_root = w
            .parent_wbs_id
            .is_none_or(|p| !wbs.contains(&(w.proj_id, p)));
        if let (true, Some(name)) = (is_root, w.name.as_deref()) {
            root_names.entry(w.proj_id).or_insert(name);
        }
    }
    data.projects
        .iter()
        .filter(|p| !std::ptr::eq(*p, opened))
        .map(|p| {
            let id = p.short_name.as_deref();
            let root_name = || root_names.get(&p.proj_id).copied();
            let name = p.name.as_deref().or_else(root_name);
            Ok(OtherProject {
                id: copy_text(text, "names of other projects", id)?,
                name: copy_text(text, "names of other projects", name)?,
                activities: activities.get(&p.proj_id).copied().unwrap_or(0),
            })
        })
        .collect()
}

/// Copy text that other output may repeat, counting it in `budget` first.
fn copy_text(
    budget: &TextBudget,
    context: &'static str,
    text: Option<&str>,
) -> MppResult<Option<String>> {
    budget.charge(context, text.map_or(0, str::len))?;
    Ok(text.map(str::to_string))
}

/// Collects the relations that have one end in another project.
struct ExternalLinks<'a> {
    /// The activities in the file.
    keys: &'a [ActivityKey<'a>],
    proj_id: Option<i32>,
    /// Those activities by ID, built on the first link.
    activities: Option<IdMap<&'a ActivityKey<'a>>>,
    /// Project IDs (short names) by object ID.
    projects: IdMap<&'a str>,
    /// Relation IDs seen: a PMXML file can list a relation under both its
    /// projects.
    seen: IdSet,
    links: Vec<ExternalLink>,
    /// Many links can name one activity, so their text is counted.
    text: &'a TextBudget,
}

impl<'a> ExternalLinks<'a> {
    fn new(
        data: &'a P6Data<'a>,
        keys: &'a [ActivityKey<'a>],
        proj_id: Option<i32>,
        text: &'a TextBudget,
    ) -> Self {
        ExternalLinks {
            text,
            keys,
            proj_id,
            activities: None,
            projects: data
                .projects
                .iter()
                .filter_map(|p| Some((p.proj_id?, p.short_name.as_deref()?)))
                .collect(),
            seen: IdSet::default(),
            links: Vec::new(),
        }
    }

    /// Add `relation`, whose other end is `direction` to `task`.
    fn add(
        &mut self,
        unread: &mut UnreadCounts,
        relation: &P6Relation,
        task: i32,
        direction: ExternalDirection,
    ) -> MppResult<()> {
        if relation
            .task_pred_id
            .is_some_and(|id| !self.seen.insert(id))
        {
            return Ok(());
        }
        let (other_id, other_project, names) = match direction {
            ExternalDirection::Predecessor => (
                relation.pred_task_id,
                relation.pred_proj_id,
                relation.names.as_ref().map(|n| &n.predecessor),
            ),
            ExternalDirection::Successor => (
                relation.task_id,
                relation.proj_id,
                relation.names.as_ref().map(|n| &n.successor),
            ),
        };
        let keys = self.keys;
        let activity = self
            .activities
            .get_or_insert_with(|| keys.iter().map(|a| (a.task_id, a)).collect())
            .get(&other_id)
            .copied();
        // The other activity should be in this project and is not there.
        if activity.is_none() && other_project.is_some() && other_project == self.proj_id {
            unread.add("links to missing activities", 1);
            return Ok(());
        }
        let project_id = activity.and_then(|a| a.proj_id).or(other_project);
        let project = project_id
            .and_then(|id| self.projects.get(&id).copied())
            .or_else(|| names.and_then(|n| n.project.as_deref()));
        let other_activity = activity
            .and_then(|a| a.task_code.as_deref())
            .or_else(|| names.and_then(|n| n.activity.as_deref()));
        self.links.push(ExternalLink {
            task_unique_id: task,
            direction,
            other_project: copy_text(self.text, "links to other projects", project)?,
            other_activity: copy_text(self.text, "links to other projects", other_activity)?,
            link_type: relation.relation_type,
            lag: hours(relation.lag_hr_cnt.unwrap_or(0.0)),
        });
        Ok(())
    }
}

/// Minutes per day, minutes per week and days per month.
type Periods = (i32, i32, i32);

/// The calendars activities run on.
///
/// P6 turns an activity's hours into days with the hours per period of the
/// calendar it is assigned to (P6 EPPM help, "Time Periods"), which MPXJ
/// reads from the same calendar columns.
struct TaskCalendars<'a> {
    by_id: IdMap<TaskCalendar<'a>>,
    default: Option<i32>,
}

struct TaskCalendar<'a> {
    hours: CalendarHours<'a>,
    /// Minutes per day, week and month, if not the project's.
    periods: Option<[i32; 3]>,
}

/// The file's calendars, with any day of very many working periods merged as
/// for float, so that no calendar makes every measurement slow.
fn quick_calendars<'c, 'a>(calendars: &'c [P6Calendar<'a>]) -> Cow<'c, [P6Calendar<'a>]> {
    let slow = |ranges: &[(u32, u32)]| ranges.len() > MAX_SEPARATE_RANGES;
    let any_slow = calendars.iter().any(|c| {
        c.days.iter().any(|d| slow(&d.ranges)) || c.exceptions.iter().any(|e| slow(&e.ranges))
    });
    if !any_slow {
        return Cow::Borrowed(calendars);
    }
    let mut calendars = calendars.to_vec();
    for calendar in &mut calendars {
        for day in &mut calendar.days {
            day.ranges = bounded_ranges(&day.ranges);
        }
        for exception in &mut calendar.exceptions {
            exception.ranges = bounded_ranges(&exception.ranges);
        }
    }
    Cow::Owned(calendars)
}

impl<'a> TaskCalendars<'a> {
    /// `same_periods`: every calendar uses the project's hours per period.
    fn new(
        calendars: &'a [P6Calendar],
        default: Option<&P6Calendar>,
        project: Periods,
        same_periods: bool,
    ) -> Self {
        let mut by_id = id_map(calendars.len());
        for calendar in calendars {
            by_id.entry(calendar.clndr_id).or_insert_with(|| {
                let own = calendar_period_minutes([None; 3], Some(calendar));
                let month = usable(calendar.month_hr_cnt)
                    .map(|h| (h * 60.0).round() as i32)
                    .unwrap_or_else(|| own.0.saturating_mul(own.2));
                TaskCalendar {
                    hours: CalendarHours::new(calendar),
                    periods: (own != project && !same_periods).then_some([own.0, own.1, month]),
                }
            });
        }
        TaskCalendars {
            by_id,
            default: default.map(|c| c.clndr_id),
        }
    }

    /// An activity's own calendar, or the project's default one.
    fn get(&self, activity: &P6Activity) -> Option<&TaskCalendar<'a>> {
        activity
            .clndr_id
            .and_then(|id| self.by_id.get(&id))
            .or_else(|| self.default.and_then(|id| self.by_id.get(&id)))
    }

    /// Hours an activity has taken: working time from its actual start to its
    /// actual finish, or to the data date while it is in progress, less any
    /// time it was suspended. Ported from `TableProjectReader`'s actual
    /// duration, and P6's help ("Durations Columns of the Activity Table")
    /// defines it the same way. A milestone takes no time. `None` if the
    /// activity has not started, has neither date, is marked complete without
    /// an actual finish (when it ended is then unknown), or has no calendar
    /// with working time.
    fn hours_taken(&self, activity: &P6Activity, data_date: Option<MppDateTime>) -> Option<f64> {
        let start = activity.act_start_date?;
        if is_milestone(activity.activity_type) {
            return Some(0.0);
        }
        let end = activity
            .act_end_date
            .or(data_date.filter(|_| !activity.completed))?;
        let calendar = &self.get(activity)?.hours;
        if !calendar.week_has_work() {
            return None;
        }
        let seconds = |from, to| {
            if from < to {
                working_seconds(calendar, from, to)
            } else {
                0
            }
        };
        // Without a resume date it is suspended up to the end.
        let suspended = activity.suspend_date.map_or(0, |from| {
            let to = activity.resume_date.unwrap_or(end).min(end);
            seconds(from.max(start), to)
        });
        let taken = seconds(start, end).saturating_sub(suspended).max(0);
        Some(taken as f64 / 3600.0)
    }
}

/// An activity's dates, duration and work in a baseline project.
struct BaselineValues<'a> {
    /// By Activity ID. `None` for an ID used more than once.
    by_activity: HashMap<&'a str, Option<Baseline>>,
}

impl<'a> BaselineValues<'a> {
    /// Ported from `AbstractBaselineStrategy.populateBaseline` with
    /// `PrimaveraBaselineStrategy`: activities are matched by Activity ID.
    ///
    /// The values are the baseline's current ones, MPXJ's
    /// `CURRENT_ATTRIBUTES`. MPXJ's default is `PLANNED_ATTRIBUTES`. P6's own
    /// baseline columns are defined as the current dates: "BL1 Finish: The
    /// current finish date of the activity in the primary baseline. Set to
    /// the activity planned finish date while the activity is not started,
    /// the remaining finish date while the activity is in progress, and the
    /// actual finish date once the activity is completed" (P6 EPPM help,
    /// "Dates Columns of the Activity Table"). The two differ only where the
    /// baseline was taken after work had started.
    fn new(baseline: &'a P6Baseline<'a>, calendars: &TaskCalendars) -> Self {
        let mut costs: IdMap<f64> = IdMap::default();
        for a in &baseline.assignments {
            let cost = sum_options(&[a.act_reg_cost, a.act_ot_cost, a.remain_cost]);
            *costs.entry(a.task_id).or_default() += cost.unwrap_or(0.0);
        }
        let mut by_activity = HashMap::new();
        for a in &baseline.activities {
            let Some(code) = a.task_code.as_deref() else {
                continue;
            };
            let (start, finish) = current_dates(a);
            let values = Baseline {
                start,
                finish,
                duration: durations(a, calendars, baseline.data_date)
                    .at_completion
                    .map(hours),
                work: sum_options(&[
                    a.act_work_qty,
                    a.act_equip_qty,
                    a.remain_work_qty,
                    a.remain_equip_qty,
                ])
                .map(hours),
                cost: costs.get(&a.task_id).copied(),
            };
            by_activity
                .entry(code)
                .and_modify(|v| *v = None)
                .or_insert(Some(values));
        }
        BaselineValues { by_activity }
    }

    fn get(&self, activity: &P6Activity) -> Baseline {
        activity
            .task_code
            .as_deref()
            .and_then(|code| self.by_activity.get(code)?.clone())
            .unwrap_or_default()
    }
}

/// What every activity of a project needs to become a task.
struct ActivityContext<'a> {
    longest_path: bool,
    critical_limit_hours: f64,
    calendars: &'a TaskCalendars<'a>,
    /// The project's data date.
    data_date: Option<MppDateTime>,
    baseline: Option<&'a BaselineValues<'a>>,
}

/// A copy of `text` for the model.
fn owned(text: &Option<Cow<str>>) -> Option<String> {
    text.as_deref().map(str::to_string)
}

fn new_wbs_task(
    w: &P6Wbs,
    unique_id: i32,
    parent_uid: Option<i32>,
    level: i32,
    path: &str,
) -> Task {
    Task {
        name: owned(&w.name),
        outline_level: level,
        parent_task_unique_id: parent_uid,
        wbs: Some(path.to_string()),
        summary: true,
        ..blank_task(unique_id)
    }
}

/// Duration % complete, 0-100. PMXML carries it directly; for XER it is
/// derived from planned and remaining duration, ported from
/// `TableProjectReader.calculateDurationPercentComplete`.
fn duration_percent_complete(a: &P6Activity) -> f64 {
    a.duration_pct_complete.unwrap_or_else(|| {
        let target = a.target_drtn_hr_cnt.unwrap_or(0.0);
        let remain = a.remain_drtn_hr_cnt.unwrap_or(0.0);
        if target == 0.0 {
            if remain == 0.0 && a.completed {
                100.0
            } else {
                0.0
            }
        } else if remain < target {
            ((target - remain) * 100.0) / target
        } else {
            0.0
        }
    })
}

/// Units % complete, 0-100. PMXML carries it; for XER it is actual units
/// over actual and remaining units, ported from
/// `TableProjectReader.calculateUnitsPercentComplete`. P6's help defines it
/// the same way ("Actual Units divided by At Completion Units").
///
/// Without actual units that is 0%, even for a finished activity: MPXJ does
/// the same, and P6's help says nothing about one. A caller that wants to
/// know whether an activity has finished should use its actual finish.
fn units_percent_complete(a: &P6Activity) -> f64 {
    a.units_pct_complete.unwrap_or_else(|| {
        let total = |values: [Option<f64>; 2]| sum_options(&values).unwrap_or(0.0);
        let actual = total([a.act_work_qty, a.act_equip_qty]);
        let at_completion = actual + total([a.remain_work_qty, a.remain_equip_qty]);
        if actual == 0.0 || at_completion == 0.0 {
            0.0
        } else {
            actual * 100.0 / at_completion
        }
    })
}

/// The percent complete P6 shows, 0-100: duration, physical or units, as
/// the activity's percent complete type says. Ported from
/// `Task.calculateActivityPercentComplete`, where no type means duration.
/// A PMXML file has the result too, and then that is used.
fn shown_percent_complete(a: &P6Activity) -> f64 {
    a.pct_complete
        .unwrap_or_else(|| match a.percent_complete_type {
            Some(PercentCompleteType::Physical) => a.phys_complete_pct.unwrap_or(0.0),
            Some(PercentCompleteType::Units) => units_percent_complete(a),
            Some(PercentCompleteType::Duration) | None => duration_percent_complete(a),
        })
}

/// Snap float-division noise (11.000000000000004 -> 11.0) without losing
/// genuine sub-percent precision.
fn snap_percent(percent: f64) -> f64 {
    (percent * 10_000.0).round() / 10_000.0
}

/// An activity's start and finish. Selection chains ported from the
/// populateField calls in TableProjectReader / XmlProjectReader: exported
/// value (PMXML only), then actual, remaining-early, planned, early.
fn current_dates(a: &P6Activity) -> (Option<MppDateTime>, Option<MppDateTime>) {
    let start = a
        .start_date
        .or(a.act_start_date)
        .or(a.restart_date)
        .or(a.target_start_date)
        .or(a.early_start_date);
    let finish = a
        .finish_date
        .or(a.act_end_date)
        .or(a.reend_date)
        .or(a.target_end_date)
        .or(a.early_end_date);

    // For milestones P6 populates the meaningful end only; mirror it to
    // the other, ported from XmlProjectReader's milestone date fix-up.
    match a.activity_type {
        Some(ActivityType::StartMilestone) => (start, start),
        Some(ActivityType::FinishMilestone) => (finish, finish),
        _ => (start, finish),
    }
}

/// An activity's actual and at-completion durations in hours.
struct Durations {
    actual: Option<f64>,
    at_completion: Option<f64>,
}

/// PMXML carries both. XER has neither: actual duration is then measured on
/// the activity's calendar, and at completion is actual plus remaining (only
/// actual once it has finished). MPXJ measures the latter from start to
/// finish instead, which also counts any gap between the data date and the
/// start of the remaining work.
///
/// Where nothing can be measured, without a data date or a calendar, actual
/// is planned less remaining, never negative.
fn durations(
    a: &P6Activity,
    calendars: &TaskCalendars,
    data_date: Option<MppDateTime>,
) -> Durations {
    let target = a.target_drtn_hr_cnt;
    let remain = a.remain_drtn_hr_cnt;
    let finished = a.act_end_date.is_some();
    let actual = a.act_start_date.map(|_| {
        a.actual_drtn_hr_cnt
            .or_else(|| calendars.hours_taken(a, data_date))
            .unwrap_or_else(|| (target.unwrap_or(0.0) - remain.unwrap_or(0.0)).max(0.0))
    });
    let at_completion = a
        .at_completion_drtn_hr_cnt
        .or_else(|| sum_options(&[actual, if finished { None } else { remain }]).or(target));
    Durations {
        actual,
        at_completion,
    }
}

fn new_activity_task(
    a: &P6Activity,
    unique_id: i32,
    parent_uid: Option<i32>,
    level: i32,
    parent_path: &str,
    context: &ActivityContext,
) -> Task {
    let percent_complete = snap_percent(shown_percent_complete(a));
    let (start, finish) = current_dates(a);
    let milestone = is_milestone(a.activity_type);
    let durations = durations(a, context.calendars, context.data_date);
    let periods = context.calendars.get(a).and_then(|c| c.periods);

    let actual_work = sum_options(&[a.act_work_qty, a.act_equip_qty]);
    let remaining_work = sum_options(&[a.remain_work_qty, a.remain_equip_qty]);
    let work = sum_options(&[actual_work, remaining_work]);
    let target_work = sum_options(&[a.target_work_qty, a.target_equip_qty]);

    // Slack: P6 exports only total float; start/finish slack are inferred
    // the way MPXJ's SlackHelper.inferSlack does.
    // A PMXML file without it has all three calculated (see `float`).
    let total = a.total_float_hr_cnt;
    let (start_slack, finish_slack, total_slack) =
        match (a.act_start_date, a.act_end_date, a.calculated_float) {
            (_, Some(_), _) => (Some(0.0), Some(0.0), Some(0.0)),
            (_, None, Some(float)) => (float.start, float.finish, float.total),
            (Some(_), None, None) => (Some(0.0), total, total),
            (None, None, None) => (total, total, total),
        };

    // Critical flag. For total-float projects: float at or under the
    // project threshold (ported from the standard P6 definition MPXJ's
    // Task.calculateCritical approximates); completed activities are never
    // critical. For longest-path projects MPXJ forces false; this port
    // uses P6's own driving-path flag instead (see build_project).
    let critical = if a.completed {
        false
    } else if context.longest_path {
        a.driving_path
    } else if a.calculated_float.is_some() {
        // Ported from MPXJ's Task.calculateCritical: an activity that has
        // finished, or is 100% complete by duration, is not critical.
        a.act_end_date.is_none()
            && snap_percent(duration_percent_complete(a)) as i32 != 100
            && total_slack.is_some_and(|f| f <= context.critical_limit_hours)
    } else {
        a.total_float_hr_cnt
            .map(|f| f <= context.critical_limit_hours)
            .unwrap_or(false)
    };

    Task {
        name: owned(&a.name),
        outline_level: level,
        parent_task_unique_id: parent_uid,
        // Activities inherit their parent WBS path, matching
        // MatchPrimaveraWBS = true (MPXJ's default).
        wbs: Some(parent_path.to_string()),
        start,
        finish,
        actual_start: a.act_start_date,
        actual_finish: a.act_end_date,
        duration: durations.at_completion.map(hours),
        actual_duration: durations.actual.map(hours),
        planned_duration: a.target_drtn_hr_cnt.map(hours),
        remaining_duration: a.remain_drtn_hr_cnt.map(hours),
        work: work.map(hours),
        actual_work: actual_work.map(hours),
        percent_complete,
        percent_complete_type: a.percent_complete_type,
        physical_percent_complete: a.phys_complete_pct.map(snap_percent),
        activity_id: owned(&a.task_code),
        activity_type: a.activity_type,
        early_start: a.early_start_date.or(a.restart_date),
        early_finish: a.early_end_date.or(a.reend_date),
        late_start: a.late_start_date,
        late_finish: a.late_end_date,
        free_slack: a.free_float_hr_cnt.map(hours),
        start_slack: start_slack.map(hours),
        finish_slack: finish_slack.map(hours),
        total_slack: total_slack.map(hours),
        critical,
        milestone,
        constraint_type: a.cstr_type,
        constraint_date: a.cstr_date,
        secondary_constraint_type: a.cstr_type2,
        secondary_constraint_date: a.cstr_date2,
        external_early_start: a.external_early_start_date,
        external_late_finish: a.external_late_end_date,
        minutes_per_day: periods.map(|p| p[0]),
        minutes_per_week: periods.map(|p| p[1]),
        minutes_per_month: periods.map(|p| p[2]),
        calendar_unique_id: a.clndr_id,
        // The values in the project's baseline, if the file has one. If not,
        // P6's planned ("target") values play that role, matching MPXJ's
        // PLANNED_ATTRIBUTES baseline strategy. Genuine P6 exports always
        // carry planned dates; the presence gate only matters for sparse
        // synthetic files, where an activity without planned dates should
        // read as "no baseline" rather than inheriting a baseline duration.
        baseline: if let Some(baseline) = context.baseline {
            baseline.get(a)
        } else if a.target_start_date.is_some() || a.target_end_date.is_some() {
            Baseline {
                start: a.target_start_date,
                finish: a.target_end_date,
                duration: a.target_drtn_hr_cnt.map(hours),
                work: target_work.map(hours),
                cost: None, // rolled up from assignments later
            }
        } else {
            Baseline::default()
        },
        ..blank_task(unique_id)
    }
}

pub(crate) fn blank_task(unique_id: i32) -> Task {
    Task {
        unique_id,
        id: 0,
        name: None,
        outline_level: 1,
        parent_task_unique_id: None,
        wbs: None,
        activity_id: None,
        activity_type: None,
        active: true,
        start: None,
        finish: None,
        actual_start: None,
        actual_finish: None,
        duration: None,
        actual_duration: None,
        work: None,
        actual_work: None,
        percent_complete: 0.0,
        planned_duration: None,
        remaining_duration: None,
        percent_complete_type: None,
        physical_percent_complete: None,
        early_start: None,
        early_finish: None,
        late_start: None,
        late_finish: None,
        free_slack: None,
        start_slack: None,
        finish_slack: None,
        total_slack: None,
        critical: false,
        milestone: false,
        summary: false,
        // P6 has no manual scheduling concept; everything is scheduled.
        task_mode: TaskMode::AutoScheduled,
        constraint_type: crate::model::ConstraintType::AsSoonAsPossible,
        constraint_date: None,
        secondary_constraint_type: None,
        secondary_constraint_date: None,
        external_early_start: None,
        external_late_finish: None,
        deadline: None,
        calendar_unique_id: None,
        minutes_per_day: None,
        minutes_per_week: None,
        minutes_per_month: None,
        cost: None,
        actual_cost: None,
        notes: None,
        predecessors: Vec::new(),
        baseline: Baseline::default(),
        baselines: Default::default(),
        custom_fields: Vec::new(),
    }
}

/// Sum the `Some` entries; `None` only if every entry is `None`.
fn sum_options(values: &[Option<f64>]) -> Option<f64> {
    if values.iter().all(Option::is_none) {
        None
    } else {
        Some(values.iter().flatten().sum())
    }
}

/// What a WBS row's percent complete needs to know of the work below it.
///
/// Oracle's P6 data dictionary defines "Duration % Complete" of an activity,
/// WBS or project as planned less remaining duration, over planned duration,
/// always 0 to 100. The WBS fields in its web services reference define the
/// two: "the total working days between planned start and finish dates in the
/// WBS" (`SummaryPlannedDuration`) and "the total working time from the WBS
/// remaining start date to the remaining finish date"
/// (`SummaryRemainingDuration`), where the start is the earliest "of all
/// activities assigned to the WBS". So no activity type is left out. The
/// planned dates are the project's current ones, as in the data dictionary,
/// not its baseline's, where the web services page says "baseline planned
/// duration" for the percentage (`SummaryDurationPercentComplete`). P6's
/// schedule percent complete is another measure, of where the data date falls
/// between the baseline dates, and not of progress. MPXJ has neither for a
/// WBS row.
#[derive(Debug, Default, Clone, Copy)]
struct Progress {
    planned_start: Option<MppDateTime>,
    planned_finish: Option<MppDateTime>,
    remaining_start: Option<MppDateTime>,
    remaining_finish: Option<MppDateTime>,
    /// Whether there are activities, whether any has started, and whether
    /// any has not finished.
    any: bool,
    started: bool,
    unfinished: bool,
    calendar: SharedCalendar,
}

/// The calendar that all activities below a WBS row use, if it is one.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum SharedCalendar {
    #[default]
    Unknown,
    One(i32),
    Mixed,
}

impl Progress {
    fn of(a: &P6Activity, calendars: &TaskCalendars) -> Progress {
        let finished = a.act_end_date.is_some() || a.completed;
        // Without remaining dates an unfinished activity has its early, or
        // its planned ones.
        let remaining = |dates: [Option<MppDateTime>; 3]| {
            let date = dates.into_iter().flatten().next();
            date.filter(|_| !finished)
        };
        Progress {
            planned_start: a.target_start_date.or(a.target_end_date),
            planned_finish: a.target_end_date.or(a.target_start_date),
            remaining_start: remaining([a.restart_date, a.early_start_date, a.target_start_date]),
            remaining_finish: remaining([a.reend_date, a.early_end_date, a.target_end_date]),
            any: true,
            started: finished || a.act_start_date.is_some() || a.in_progress,
            unfinished: !finished,
            calendar: match a.clndr_id.filter(|id| calendars.by_id.contains_key(id)) {
                Some(id) => SharedCalendar::One(id),
                None => calendars
                    .default
                    .map_or(SharedCalendar::Unknown, SharedCalendar::One),
            },
        }
    }

    fn add(&mut self, other: Progress) {
        self.planned_start = min_option(self.planned_start, other.planned_start);
        self.planned_finish = max_option(self.planned_finish, other.planned_finish);
        self.remaining_start = min_option(self.remaining_start, other.remaining_start);
        self.remaining_finish = max_option(self.remaining_finish, other.remaining_finish);
        self.any |= other.any;
        self.started |= other.started;
        self.unfinished |= other.unfinished;
        self.calendar = match (self.calendar, other.calendar) {
            (SharedCalendar::Unknown, calendar) | (calendar, SharedCalendar::Unknown) => calendar,
            (a, b) if a == b => a,
            _ => SharedCalendar::Mixed,
        };
    }

    /// Duration percent complete, in whole percent. It departs from P6's
    /// formula in two ways. It is less than 100 while any activity has not
    /// finished, where the formula gives 100 if only milestones are left. And
    /// it is 0 until an activity has started, where the formula gives more if
    /// the remaining dates now span less time than the planned ones.
    ///
    /// It is also 0 when the remaining time is not known: an unfinished row
    /// without remaining dates, or with a start after the finish.
    fn percent_complete(&self, calendars: &TaskCalendars) -> f64 {
        if !self.unfinished {
            return if self.any { 100.0 } else { 0.0 };
        }
        if !self.started {
            return 0.0;
        }
        let (Some(remaining_start), Some(remaining_finish)) =
            (self.remaining_start, self.remaining_finish)
        else {
            return 0.0;
        };
        if remaining_start > remaining_finish {
            return 0.0;
        }
        // Ported from `RollupHelper.rollupCalendars`: the calendar all
        // activities share, or the project's default one.
        let id = match self.calendar {
            SharedCalendar::One(id) => Some(id),
            _ => calendars.default,
        };
        let Some(calendar) = id.and_then(|id| calendars.by_id.get(&id)) else {
            return 0.0;
        };
        let seconds = |from: Option<MppDateTime>, to: Option<MppDateTime>| match (from, to) {
            (Some(from), Some(to)) if from < to => working_seconds(&calendar.hours, from, to),
            _ => 0,
        };
        let planned = seconds(self.planned_start, self.planned_finish) as f64;
        let remaining = seconds(Some(remaining_start), Some(remaining_finish)) as f64;
        if planned <= 0.0 {
            return 0.0;
        }
        ((planned - remaining) * 100.0 / planned)
            .round()
            .clamp(0.0, 99.0)
    }
}

/// Populate summary (WBS) rows from their descendants: dates min/max,
/// work/cost sums of leaf values, percent complete from planned and remaining
/// dates (see [`Progress`]). Summaries keep `critical: false`: P6 has no WBS-level
/// criticality (MS Project's scheduler computes summary slack from summary
/// dates, which P6 data cannot reproduce), and inferring it from children
/// over-marks bands that merely contain critical work. Bottom-up: children
/// always appear after their parent in outline order, so a reverse pass
/// accumulates correctly.
fn rollup_summaries(tasks: &mut [Task], progress: &[Progress], calendars: &TaskCalendars) {
    #[derive(Default, Clone)]
    struct Acc {
        start: Option<crate::util::MppDateTime>,
        finish: Option<crate::util::MppDateTime>,
        work: f64,
        has_work: bool,
        cost: f64,
        has_cost: bool,
        actual_cost: f64,
        baseline_cost: f64,
        has_baseline_cost: bool,
        progress: Progress,
        baseline_start: Option<crate::util::MppDateTime>,
        baseline_finish: Option<crate::util::MppDateTime>,
    }

    let mut accs: IdMap<Acc> = IdMap::default();

    for idx in (0..tasks.len()).rev() {
        let (uid, parent) = (tasks[idx].unique_id, tasks[idx].parent_task_unique_id);

        let mut progress = progress[idx];
        if tasks[idx].summary {
            if let Some(acc) = accs.remove(&uid) {
                let t = &mut tasks[idx];
                t.start = min_option(t.start, acc.start);
                t.finish = max_option(t.finish, acc.finish);
                if acc.has_work {
                    t.work = Some(hours(acc.work));
                }
                if acc.has_cost {
                    t.cost = Some(acc.cost);
                    t.actual_cost = Some(acc.actual_cost);
                }
                if acc.has_baseline_cost {
                    t.baseline.cost = Some(acc.baseline_cost);
                }
                // Summaries inherit the baseline span of their subtree,
                // mirroring the stored summary baselines MS Project files
                // carry (deliverable variance and planned-% need them).
                t.baseline.start = acc.baseline_start;
                t.baseline.finish = acc.baseline_finish;
                progress = acc.progress;
                t.percent_complete = progress.percent_complete(calendars);
            }
        }

        let Some(parent) = parent else { continue };
        let t = &tasks[idx];
        let up = accs.entry(parent).or_default();
        up.start = min_option(up.start, t.start);
        up.finish = max_option(up.finish, t.finish);
        if let Some(w) = t.work {
            up.work += w.value;
            up.has_work = true;
        }
        if let Some(c) = t.cost {
            up.cost += c;
            up.has_cost = true;
            up.actual_cost += t.actual_cost.unwrap_or(0.0);
        }
        if let Some(c) = t.baseline.cost {
            up.baseline_cost += c;
            up.has_baseline_cost = true;
        }
        up.baseline_start = min_option(up.baseline_start, t.baseline.start);
        up.baseline_finish = max_option(up.baseline_finish, t.baseline.finish);
        up.progress.add(progress);
    }
}

/// Days from 1970-01-01 (Howard Hinnant's days-from-civil algorithm).
fn days_from_civil(date: crate::util::MppDate) -> i64 {
    let (mut y, m, d) = (date.year as i64, date.month as i64, date.day as i64);
    if m <= 2 {
        y -= 1;
    }
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Day of week, Sunday = 0 (1970-01-01 was a Thursday).
fn weekday_index(date: crate::util::MppDate) -> usize {
    ((days_from_civil(date) + 4).rem_euclid(7)) as usize
}

/// A P6 calendar prepared for working-hour sums: each weekday's ranges
/// and hours, and the exceptions by date.
pub(super) struct CalendarHours<'a> {
    week: [Vec<(u32, u32)>; 7],
    week_hours: [f64; 7],
    /// In order of date, one for each.
    exceptions: Vec<ExceptionHours<'a>>,
    /// Every working period starts and ends on a quarter of an hour.
    quarter_hours: bool,
}

struct ExceptionHours<'a> {
    date: crate::util::MppDate,
    ranges: &'a [(u32, u32)],
    /// Whole-day hours.
    hours: f64,
    /// Working seconds that this exception and those before it add over
    /// their weekdays.
    added: i64,
}

/// Whether a time of day is on a quarter of an hour.
fn on_quarter_hour(seconds: u32) -> bool {
    seconds.is_multiple_of(900)
}

/// Hours of a whole day's ranges, summed range by range.
fn range_hours(ranges: &[(u32, u32)]) -> f64 {
    ranges
        .iter()
        .map(|&(s, e)| (e.saturating_sub(s)) as f64 / 3600.0)
        .sum()
}

/// Hours of a day's ranges between `lo` and `hi` seconds.
fn clipped_hours(ranges: &[(u32, u32)], lo: u32, hi: u32) -> f64 {
    ranges
        .iter()
        .map(|&(s, e)| {
            let s = s.max(lo);
            let e = e.min(hi);
            e.saturating_sub(s) as f64 / 3600.0
        })
        .sum()
}

/// Working seconds of a whole day's ranges.
fn range_seconds(ranges: &[(u32, u32)]) -> i64 {
    ranges
        .iter()
        .map(|&(s, e)| i64::from(e.saturating_sub(s)))
        .sum()
}

impl<'a> CalendarHours<'a> {
    pub(super) fn new(cal: &'a P6Calendar) -> Self {
        // A calendar with no day data at all reads as a standard Mon-Fri
        // 08:00-16:00 week, the same fallback build_calendar applies.
        let no_day_data = cal.days.iter().all(|d| !d.present);
        let week: [Vec<(u32, u32)>; 7] = std::array::from_fn(|i| {
            if no_day_data {
                if (1..=5).contains(&i) {
                    vec![(8 * 3600, 16 * 3600)]
                } else {
                    Vec::new()
                }
            } else {
                cal.days[i].ranges.clone()
            }
        });
        let week_hours = std::array::from_fn(|i| range_hours(&week[i]));
        let mut exceptions: Vec<_> = cal
            .exceptions
            .iter()
            .map(|e| ExceptionHours {
                date: e.date,
                ranges: &e.ranges,
                hours: range_hours(&e.ranges),
                added: range_seconds(&e.ranges) - range_seconds(&week[weekday_index(e.date)]),
            })
            .collect();
        sort_dedup_keep_last(&mut exceptions, |e| e.date);
        let mut running = 0i64;
        for exception in &mut exceptions {
            running = running.saturating_add(exception.added);
            exception.added = running;
        }
        let quarter_hours = week
            .iter()
            .map(Vec::as_slice)
            .chain(exceptions.iter().map(|e| e.ranges))
            .flatten()
            .all(|&(start, end)| on_quarter_hour(start) && on_quarter_hour(end));
        CalendarHours {
            week,
            week_hours,
            exceptions,
            quarter_hours,
        }
    }

    /// Whether any weekday has working time.
    pub(super) fn week_has_work(&self) -> bool {
        self.week.iter().any(|r| range_seconds(r) > 0)
    }

    /// Ranges in force on `day`, and their whole-day hours.
    pub(super) fn day(&self, day: crate::util::MppDate) -> (&[(u32, u32)], f64) {
        match self.exceptions.binary_search_by_key(&day, |e| e.date) {
            Ok(i) => (self.exceptions[i].ranges, self.exceptions[i].hours),
            Err(_) => {
                let w = weekday_index(day);
                (&self.week[w], self.week_hours[w])
            }
        }
    }

    /// Working seconds that the exceptions strictly between `from` and `to`
    /// add over their weekdays.
    fn exception_delta(&self, from: crate::util::MppDate, to: crate::util::MppDate) -> i64 {
        // What the first `count` exceptions add.
        let added = |count: usize| count.checked_sub(1).map_or(0, |i| self.exceptions[i].added);
        added(self.exceptions.partition_point(|e| e.date < to))
            - added(self.exceptions.partition_point(|e| e.date <= from))
    }
}

/// Working hours between two timestamps on a P6 calendar: sum of each
/// day's working ranges, with single-day exceptions overriding the
/// weekday pattern, and the first/last day clipped to the start/finish
/// times so partial days count fractionally.
fn working_hours_between(
    cal: &CalendarHours,
    from_dt: crate::util::MppDateTime,
    to_dt: crate::util::MppDateTime,
) -> f64 {
    let (from, to) = (from_dt.date, to_dt.date);
    if to < from || (to == from && to_dt.seconds_since_midnight < from_dt.seconds_since_midnight) {
        return 0.0;
    }
    // Quarters of an hour add up without any rounding, in any order.
    let exact = cal.quarter_hours
        && on_quarter_hour(from_dt.seconds_since_midnight)
        && on_quarter_hour(to_dt.seconds_since_midnight);
    if !exact && days_from_civil(to) - days_from_civil(from) <= DAY_BY_DAY_MAX_DAYS {
        working_hours_day_by_day(cal, from_dt, to_dt)
    } else {
        working_hours_whole_weeks(cal, from_dt, to_dt)
    }
}

/// Spans up to this many days are summed one day and one range at a time,
/// which keeps the existing floating-point rounding.
const DAY_BY_DAY_MAX_DAYS: i64 = 3660;

fn working_hours_day_by_day(
    cal: &CalendarHours,
    from_dt: crate::util::MppDateTime,
    to_dt: crate::util::MppDateTime,
) -> f64 {
    let (from, to) = (from_dt.date, to_dt.date);
    let mut total = 0.0;
    let mut day = from;
    loop {
        let (ranges, full) = cal.day(day);
        let lo = if day == from {
            from_dt.seconds_since_midnight
        } else {
            0
        };
        let hi = if day == to {
            to_dt.seconds_since_midnight
        } else {
            24 * 3600
        };
        total += if lo == 0 && hi == 24 * 3600 {
            full
        } else {
            clipped_hours(ranges, lo, hi)
        };
        if day >= to {
            break;
        }
        day = day.plus_days(1);
    }
    total
}

/// [`working_hours_between`] for long spans: the full days in between are
/// counted as whole weeks. Equal to the day-by-day sum up to floating-point
/// rounding, and exactly if all the times are on a quarter of an hour.
fn working_hours_whole_weeks(
    cal: &CalendarHours,
    from_dt: crate::util::MppDateTime,
    to_dt: crate::util::MppDateTime,
) -> f64 {
    working_seconds(cal, from_dt, to_dt) as f64 / 3600.0
}

/// Working seconds between two timestamps: whole weeks, then the leftover
/// days one by one, then corrected for the exceptions inside the span.
/// `from_dt` is not after `to_dt`.
pub(super) fn working_seconds(
    cal: &CalendarHours,
    from_dt: crate::util::MppDateTime,
    to_dt: crate::util::MppDateTime,
) -> i64 {
    const DAY: u32 = 24 * 3600;
    let (from, to) = (from_dt.date, to_dt.date);
    let clipped_seconds = |ranges: &[(u32, u32)], lo: u32, hi: u32| -> i64 {
        if lo == 0 && hi == DAY {
            return range_seconds(ranges);
        }
        ranges
            .iter()
            .map(|&(s, e)| i64::from(e.min(hi).saturating_sub(s.max(lo))))
            .sum()
    };
    if from == to {
        return clipped_seconds(
            cal.day(from).0,
            from_dt.seconds_since_midnight,
            to_dt.seconds_since_midnight,
        );
    }
    let mut total =
        clipped_seconds(cal.day(from).0, from_dt.seconds_since_midnight, DAY).saturating_add(
            clipped_seconds(cal.day(to).0, 0, to_dt.seconds_since_midnight),
        );
    let between = days_from_civil(to) - days_from_civil(from) - 1;
    let week: i64 = cal.week.iter().map(|r| range_seconds(r)).sum();
    total = total.saturating_add((between / 7).saturating_mul(week));
    let first_leftover = from.plus_days(1 + between / 7 * 7);
    for offset in 0..between % 7 {
        let day = first_leftover.plus_days(offset);
        total = total.saturating_add(range_seconds(&cal.week[weekday_index(day)]));
    }
    total.saturating_add(cal.exception_delta(from, to))
}

/// Alphanumeric ("natural") string ordering: digit runs compare as
/// numbers, other runs as text. Ported in spirit from MPXJ's
/// AlphanumComparator, which ActivitySorter uses for Activity IDs.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    // UTF-8 bytes sort in the same order as the characters they encode, and
    // none of a longer character's bytes look like an ASCII digit.
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (na, nb) = (digit_run(a), digit_run(b));
            // Compare as numbers: longer (trimmed) digit run wins,
            // then lexicographic on equal length.
            let (ta, tb) = (without_leading_zeros(na), without_leading_zeros(nb));
            let ord = ta
                .len()
                .cmp(&tb.len())
                .then_with(|| ta.cmp(tb))
                .then_with(|| na.len().cmp(&nb.len()));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            (a, b) = (&a[na.len()..], &b[nb.len()..]);
        } else if x != y {
            return x.cmp(y);
        } else {
            (a, b) = (&a[1..], &b[1..]);
        }
    }
    a.len().min(1).cmp(&b.len().min(1))
}

/// The digits that `text` starts with.
fn digit_run(text: &[u8]) -> &[u8] {
    let end = text.iter().position(|c| !c.is_ascii_digit());
    &text[..end.unwrap_or(text.len())]
}

fn without_leading_zeros(digits: &[u8]) -> &[u8] {
    let start = digits.iter().position(|&c| c != b'0');
    &digits[start.unwrap_or(digits.len())..]
}

fn min_option<T: Ord + Copy>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (x, None) | (None, x) => x,
    }
}

fn max_option<T: Ord + Copy>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (x, None) | (None, x) => x,
    }
}

/// Convert a parsed P6 calendar to the model shape.
fn build_calendar(c: &P6Calendar) -> Calendar {
    let any_day_present = c.days.iter().any(|d| d.present);

    let days: Vec<Option<DayHours>> = (0..7)
        .map(|i| {
            let day = &c.days[i];
            if !any_day_present {
                // No day data at all (e.g. an XER calendar with an empty
                // clndr_data): fall back to a standard Mon-Fri 08:00-16:00
                // week, matching ProjectCalendarHelper.ensureWorkingTime.
                if (1..=5).contains(&i) {
                    return Some(DayHours {
                        working: true,
                        ranges: vec![TimeRange {
                            start_seconds: 8 * 3600,
                            end_seconds: 16 * 3600,
                        }],
                    });
                }
                return Some(DayHours {
                    working: false,
                    ranges: Vec::new(),
                });
            }
            Some(DayHours {
                working: !day.ranges.is_empty(),
                ranges: day
                    .ranges
                    .iter()
                    .map(|&(s, e)| TimeRange {
                        start_seconds: s,
                        end_seconds: e,
                    })
                    .collect(),
            })
        })
        .collect();

    Calendar {
        unique_id: c.clndr_id,
        name: owned(&c.name),
        base_calendar_unique_id: c.base_clndr_id,
        days,
        exceptions: c
            .exceptions
            .iter()
            .map(|e| CalendarException {
                from_date: Some(e.date),
                to_date: Some(e.date),
                working: !e.ranges.is_empty(),
                ranges: e
                    .ranges
                    .iter()
                    .map(|&(s, e)| TimeRange {
                        start_seconds: s,
                        end_seconds: e,
                    })
                    .collect(),
                name: None,
            })
            .collect(),
    }
}

/// A count of hours that can be divided by.
fn usable(hours: Option<f64>) -> Option<f64> {
    hours.filter(|h| h.is_finite() && *h > 0.0)
}

/// Work out minutes-per-day / minutes-per-week / days-per-month, in this
/// order of preference: global preferences (PMXML), the default calendar's
/// stored hour counts (XER), a computation from the default calendar's
/// working week, then MS Project's standard 480/2400/20.
fn calendar_period_minutes(
    [per_day, per_week, per_month]: [Option<f64>; 3],
    default_calendar: Option<&P6Calendar>,
) -> Periods {
    let computed = default_calendar.map(|c| {
        let mut minutes_per_week = 0.0;
        let mut working_days = 0;
        for day in &c.days {
            let day_minutes: f64 = day
                .ranges
                .iter()
                .map(|&(s, e)| (e.saturating_sub(s)) as f64 / 60.0)
                .sum();
            if day_minutes > 0.0 {
                working_days += 1;
                minutes_per_week += day_minutes;
            }
        }
        if working_days == 0 {
            (480.0, 2400.0)
        } else {
            (minutes_per_week / working_days as f64, minutes_per_week)
        }
    });

    let minutes_per_day = usable(per_day)
        .or(default_calendar.and_then(|c| usable(c.day_hr_cnt)))
        .map(|h| h * 60.0)
        .or(computed.map(|c| c.0))
        .unwrap_or(480.0);
    let minutes_per_week = usable(per_week)
        .or(default_calendar.and_then(|c| usable(c.week_hr_cnt)))
        .map(|h| h * 60.0)
        .or(computed.map(|c| c.1))
        .unwrap_or(2400.0);
    let days_per_month = usable(per_month)
        .or(default_calendar.and_then(|c| usable(c.month_hr_cnt)))
        .map(|month_hours| {
            let day_hours = minutes_per_day / 60.0;
            if day_hours > 0.0 {
                (month_hours / day_hours).round()
            } else {
                20.0
            }
        })
        .unwrap_or(20.0);

    (
        minutes_per_day.round() as i32,
        minutes_per_week.round() as i32,
        days_per_month as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekday_index_matches_known_dates() {
        // 2026-03-02 is a Monday, 1970-01-01 a Thursday, 1899-12-30 a Saturday.
        assert_eq!(weekday_index(crate::util::MppDate::new(2026, 3, 2)), 1);
        assert_eq!(weekday_index(crate::util::MppDate::new(1970, 1, 1)), 4);
        assert_eq!(weekday_index(crate::util::MppDate::new(1899, 12, 30)), 6);
    }

    #[test]
    fn working_hours_between_counts_a_standard_week() {
        let mut cal = P6Calendar::default();
        for i in 1..=5 {
            cal.days[i].present = true;
            cal.days[i].ranges = vec![(8 * 3600, 16 * 3600)];
        }
        let dt = |y, m, d, secs| crate::util::MppDateTime {
            date: crate::util::MppDate::new(y, m, d),
            seconds_since_midnight: secs,
        };
        // Mon 2026-03-02 00:00 through Sun 2026-03-08 24:00: five 8h days.
        assert!(
            (working_hours_between(
                &CalendarHours::new(&cal),
                dt(2026, 3, 2, 0),
                dt(2026, 3, 8, 24 * 3600)
            ) - 40.0)
                .abs()
                < 1e-9
        );
        // Starting mid-Monday (12:00) trims 4 working hours off the front;
        // finishing Friday 12:00 trims 4 off the back.
        assert!(
            (working_hours_between(
                &CalendarHours::new(&cal),
                dt(2026, 3, 2, 12 * 3600),
                dt(2026, 3, 6, 12 * 3600)
            ) - 32.0)
                .abs()
                < 1e-9
        );
    }

    #[test]
    fn quarter_hours_add_up_to_the_same_number_either_way() {
        let mut cal = P6Calendar::default();
        for (i, day) in cal.days.iter_mut().enumerate().skip(1) {
            day.present = true;
            day.ranges = vec![(7 * 3600 + 900 * i as u32, 12 * 3600), (46_800, 62_100)];
        }
        let base = crate::util::MppDate::new(2024, 1, 1);
        for offset in [3, 10, 10, 300] {
            cal.exceptions.push(P6CalendarException {
                date: base.plus_days(offset),
                ranges: vec![(0, 900 * offset as u32 % 86_400)],
            });
        }
        let prepared = CalendarHours::new(&cal);
        assert!(prepared.quarter_hours);
        for i in 0..1_000i64 {
            let at = |days: i64, quarter: i64| crate::util::MppDateTime {
                date: base.plus_days(days),
                seconds_since_midnight: quarter as u32 * 900,
            };
            let (from, to) = (at(i % 13 - 2, i % 97), at(i % 13 + i, i * 7 % 97));
            if from <= to {
                let fast = working_hours_whole_weeks(&prepared, from, to);
                let slow = working_hours_day_by_day(&prepared, from, to);
                assert_eq!(fast.to_bits(), slow.to_bits(), "{from:?} to {to:?}");
            }
        }
    }

    #[test]
    fn whole_weeks_matches_the_day_by_day_sum() {
        let mut cal = P6Calendar::default();
        // Uneven ranges, including minutes, on six days.
        for (i, day) in cal.days.iter_mut().enumerate().skip(1) {
            day.present = true;
            day.ranges = vec![
                (7 * 3600 + 1_200 * i as u32, 12 * 3600),
                (13 * 3600, 17 * 3600 + 900),
            ];
        }
        let base = crate::util::MppDate::new(2024, 1, 1);
        for (offset, ranges) in [
            (3, vec![]),
            (10, vec![(9 * 3600, 10 * 3600)]),
            (10, vec![]),
            (40, vec![(0, 24 * 3600)]),
        ] {
            cal.exceptions.push(P6CalendarException {
                date: base.plus_days(offset),
                ranges,
            });
        }
        let at = |days: i64, secs: u32| crate::util::MppDateTime {
            date: base.plus_days(days),
            seconds_since_midnight: secs,
        };
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..2_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let start = (seed % 60) as i64 - 5;
            let len = (seed >> 8) % 70;
            let (s1, s2) = (
                ((seed >> 16) % 86_401) as u32,
                ((seed >> 40) % 86_401) as u32,
            );
            let (from, to) = (at(start, s1), at(start + len as i64, s2));
            let prepared = CalendarHours::new(&cal);
            let fast = working_hours_whole_weeks(&prepared, from, to);
            let slow = working_hours_day_by_day(&prepared, from, to);
            assert!(
                (fast - slow).abs() < 1e-6,
                "{from:?} to {to:?}: {fast} vs {slow}"
            );
        }
    }
}

#[cfg(test)]
mod natural_cmp_tests {
    use super::natural_cmp;
    use std::cmp::Ordering;

    #[test]
    fn digit_runs_compare_numerically() {
        assert_eq!(natural_cmp("A9", "A10"), Ordering::Less);
        assert_eq!(natural_cmp("A10", "A9"), Ordering::Greater);
        assert_eq!(natural_cmp("A1000", "A1010"), Ordering::Less);
        assert_eq!(natural_cmp("A2", "A2"), Ordering::Equal);
        assert_eq!(natural_cmp("A02", "A2"), Ordering::Greater);
        assert_eq!(natural_cmp("B1", "A2"), Ordering::Greater);
    }
}
