#!/usr/bin/env python3
"""Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
version 2.1 or later.

Writes the Reading Room fixture: one invented project as PMXML and as XER.
See README.md. Usage: generate.py FOLDER [start|finish|smallest]

The dates come from the small critical path calculation below: one forward
and one backward pass over the links, in minutes of working time on each
activity's calendar, with lag on the predecessor's calendar.
"""

import sys
from datetime import date, datetime, timedelta
from xml.sax.saxutils import escape

DATA_DATE = datetime(2031, 5, 12, 7, 0)
PLANNED_START = datetime(2031, 4, 7, 8, 0)
PROJECT, NAME = "RDRM", "Reading Room"
DAYS = "Sunday Monday Tuesday Wednesday Thursday Friday Saturday".split()


# ---- Calendars -------------------------------------------------------------

class Calendar:
    def __init__(self, key, name, week, holidays, day, per_week, default):
        self.key, self.name, self.week = key, name, week
        self.holidays, self.day, self.per_week = holidays, day, per_week
        self.default = default

    def periods(self, day):
        """The working periods of a date, as pairs of datetimes."""
        if day in self.holidays:
            return []
        midnight = datetime(day.year, day.month, day.day)
        return [(midnight + timedelta(hours=a), midnight + timedelta(hours=b))
                for a, b in self.week[day.isoweekday() % 7]]

    def next_start(self, t):
        """The first moment at or after t from which work can go on."""
        day = t.date()
        while True:
            for start, finish in self.periods(day):
                if t < finish:
                    return max(t, start)
            day += timedelta(days=1)

    def last_finish(self, t):
        """The last moment at or before t up to which work was going on."""
        day = t.date()
        while True:
            for start, finish in reversed(self.periods(day)):
                if t > start:
                    return min(t, finish)
            day -= timedelta(days=1)

    def add(self, t, hours):
        """t moved forward, or back, by working hours."""
        left = timedelta(hours=abs(hours))
        while left:
            day = t.date()
            if hours > 0:
                t = self.next_start(t)
                room = next(f for s, f in self.periods(t.date()) if s <= t < f) - t
                step = min(room, left)
                t += step
            else:
                t = self.last_finish(t)
                room = t - next(s for s, f in self.periods(t.date()) if s < t <= f)
                step = min(room, left)
                t -= step
            left -= step
        return t

    def work(self, a, b):
        """Working hours from a to b, negative when b is earlier."""
        if b < a:
            return -self.work(b, a)
        total, day = timedelta(), a.date()
        while day <= b.date():
            for start, finish in self.periods(day):
                total += max(timedelta(), min(b, finish) - max(a, start))
            day += timedelta(days=1)
        return total.total_seconds() / 3600


OFFICE_DAY = [(8, 12), (13, 17)]
SITE_DAY = [(7, 12), (13, 18)]
OFFICE = Calendar(11, "Office", [[]] + [OFFICE_DAY] * 5 + [[]],
                  {date(2031, 6, 9), date(2031, 8, 13)}, 8, 40, True)
SITE = Calendar(12, "Site", [[]] + [SITE_DAY] * 5 + [[(7, 12)]],
                {date(2031, 6, 9), date(2031, 6, 10), date(2031, 8, 13)}, 10, 55, False)

# ---- The project -----------------------------------------------------------

WBS = [  # key, parent, code, name
    (100, None, PROJECT, NAME),
    (110, 100, "DES", "Design and approvals"),
    (120, 100, "GND", "Ground and frame"),
    (130, 100, "ENV", "Roof and walls"),
    (140, 100, "FIT", "Fit-out"),
    (150, 100, "OPN", "Opening"),
]

TASK, LOE = "Task Dependent", "Level of Effort"
START_MS, FINISH_MS = "Start Milestone", "Finish Milestone"


class Activity:
    def __init__(self, code, wbs, name, calendar, hours, kind=TASK, done=None,
                 constraint=None):
        """done: (actual start, actual finish or None, hours remaining)"""
        self.key = 1000 + int(code[1:])
        self.code, self.wbs, self.name, self.calendar = code, wbs, name, calendar
        self.hours, self.kind, self.constraint = hours, kind, constraint
        self.started, self.finished, self.left = done or (None, None, hours)
        self.es = self.ef = self.ls = self.lf = self.total = self.free = None


def at(month, day, hour):
    return datetime(2031, month, day, hour)


ON_OR_AFTER, ON_OR_BEFORE = "Start On or After", "Finish On or Before"
ACTIVITIES = [
    Activity("R010", 110, "Brief agreed", OFFICE, 0, START_MS, (at(4, 7, 8), at(4, 7, 8), 0)),
    Activity("R020", 110, "Sketch layouts", OFFICE, 80, TASK, (at(4, 7, 8), at(4, 18, 17), 0)),
    Activity("R030", 110, "Soil tests", SITE, 30, TASK, (at(4, 14, 7), at(4, 16, 18), 0)),
    Activity("R040", 110, "Working drawings", OFFICE, 160, TASK, (at(4, 21, 8), None, 40)),
    Activity("R050", 110, "Furniture list", OFFICE, 64),
    Activity("R060", 110, "Council review", OFFICE, 80),
    Activity("R070", 110, "Approval in hand", OFFICE, 0, FINISH_MS),
    Activity("R080", 120, "Fence and site hut", SITE, 35, TASK, (at(5, 8, 7), None, 10)),
    Activity("R090", 120, "Clear old paving", SITE, 45),
    Activity("R100", 120, "Dig footings", SITE, 60),
    Activity("R110", 120, "Lay drains", SITE, 50),
    Activity("R120", 120, "Pour footings", SITE, 40),
    Activity("R130", 120, "Order timber frame", OFFICE, 120),
    Activity("R140", 120, "Raise timber frame", SITE, 90),
    Activity("R150", 120, "Frame inspected", OFFICE, 0, FINISH_MS),
    Activity("R155", 120, "Crane on site", SITE, 0, LOE),
    Activity("R160", 130, "Roof sheets", SITE, 60),
    Activity("R170", 130, "Gutters", SITE, 25),
    Activity("R180", 130, "Wall cladding", SITE, 100),
    Activity("R190", 130, "Order windows", OFFICE, 160),
    Activity("R200", 130, "Fit windows", SITE, 45),
    Activity("R210", 130, "Weathertight", SITE, 0, FINISH_MS, None, (ON_OR_BEFORE, at(7, 11, 18))),
    Activity("R220", 140, "Wiring", SITE, 80),
    Activity("R230", 140, "Pipework", SITE, 55),
    Activity("R240", 140, "Insulation", SITE, 35),
    Activity("R250", 140, "Wall linings", SITE, 70),
    Activity("R260", 140, "Shelving made off site", OFFICE, 144),
    Activity("R270", 140, "Paint", SITE, 50),
    Activity("R280", 140, "Lay floor", SITE, 40),
    Activity("R290", 140, "Fix shelving", SITE, 45),
    Activity("R300", 140, "Fit-out supervision", OFFICE, 0, LOE),
    Activity("R310", 150, "Path and planting", SITE, 60, TASK, None, (ON_OR_AFTER, at(8, 18, 7))),
    Activity("R320", 150, "Safety checks", OFFICE, 24),
    Activity("R330", 150, "Move books in", OFFICE, 40),
    Activity("R340", 150, "Staff training", OFFICE, 16),
    Activity("R350", 150, "Remove site hut", SITE, 10),
    Activity("R360", 150, "Doors open", OFFICE, 0, FINISH_MS),
]
BY_CODE = {a.code: a for a in ACTIVITIES}

LINKS = [  # predecessor, successor, type, lag in hours
    ("R010", "R020", "FS", 0),
    ("R010", "R030", "SS", 40),
    ("R020", "R040", "FS", 0),
    ("R030", "R040", "FF", 16),
    ("R040", "R050", "SS", 176),
    ("R040", "R060", "FS", 0),
    ("R060", "R070", "FS", 0),
    ("R010", "R080", "FS", 0),
    ("R080", "R090", "FS", 0),
    ("R070", "R100", "FS", 0),
    ("R090", "R100", "FS", 10),
    ("R100", "R110", "SS", 20),
    ("R110", "R120", "FF", 5),
    ("R100", "R120", "FS", -10),
    ("R070", "R130", "FS", -40),
    ("R120", "R140", "FS", 30),
    ("R130", "R140", "FS", 0),
    ("R140", "R150", "FS", 0),
    ("R150", "R160", "FS", 0),
    ("R160", "R170", "FS", 0),
    ("R160", "R180", "SS", 20),
    ("R070", "R190", "FS", 0),
    ("R190", "R200", "FS", 0),
    ("R180", "R200", "FF", 10),
    ("R170", "R210", "FS", 0),
    ("R180", "R210", "FS", 0),
    ("R200", "R210", "FS", 0),
    ("R160", "R220", "FS", 0),
    ("R160", "R230", "FS", 5),
    ("R210", "R240", "FS", 0),
    ("R220", "R240", "FF", 10),
    ("R240", "R250", "FS", 0),
    ("R230", "R250", "FS", 0),
    ("R050", "R260", "FS", 0),
    ("R250", "R270", "SS", 40),
    ("R250", "R270", "FF", 20),
    ("R270", "R280", "FS", 24),
    ("R280", "R290", "FS", 0),
    ("R260", "R290", "FS", 0),
    ("R120", "R155", "SS", 0),
    ("R170", "R155", "FF", 0),
    ("R220", "R300", "SS", 0),
    ("R290", "R300", "FF", 0),
    ("R170", "R310", "FS", 0),
    ("R280", "R320", "FS", 0),
    ("R290", "R330", "FS", 0),
    ("R320", "R330", "FS", 0),
    # Training may end only once the move has been going for a day.
    ("R330", "R340", "SF", 8),
    ("R310", "R350", "FS", 0),
    ("R330", "R360", "FS", 0),
    ("R340", "R360", "FS", 0),
    ("R350", "R360", "FS", 0),
]


# ---- Dates -----------------------------------------------------------------

def links_of(activity, end):
    """(other activity, type, lag) for the links that schedule others."""
    for pred, succ, kind, lag in LINKS:
        here, other = (succ, pred) if end == "in" else (pred, succ)
        if here == activity.code and BY_CODE[other].kind != LOE:
            yield BY_CODE[other], kind, lag


def lag_left(pred, kind, lag):
    """An activity under way has used up lag counted from its start."""
    if kind[0] == "S" and pred.started:
        return max(0, lag - pred.calendar.work(pred.started, DATA_DATE))
    return lag


def forward(a):
    cal, earliest = a.calendar, [DATA_DATE]
    if a.constraint and a.constraint[0] == ON_OR_AFTER:
        earliest.append(a.constraint[1])
    for pred, kind, lag in links_of(a, "in"):
        if pred.finished:
            continue  # Every such lag here ran out before the data date.
        base = pred.ef if kind[0] == "F" else pred.es
        date = pred.calendar.add(base, lag_left(pred, kind, lag))
        if kind[1] == "F":
            date = cal.add(date, -a.left)
        earliest.append(date)
    start = max(earliest)
    if a.kind == FINISH_MS:
        a.es = a.ef = start
    else:
        a.es = cal.next_start(start)
        a.ef = cal.add(a.es, a.left)


def backward(a, project_finish):
    cal, latest = a.calendar, [project_finish]
    if a.constraint and a.constraint[0] == ON_OR_BEFORE:
        latest.append(a.constraint[1])
    for succ, kind, lag in links_of(a, "out"):
        base = succ.ls if kind[1] == "S" else succ.lf
        date = cal.add(base, -lag_left(a, kind, lag))
        if kind[0] == "S":
            date = cal.add(cal.next_start(date), a.left)
        latest.append(date)
    a.lf = cal.last_finish(min(latest))
    a.ls = a.lf if a.kind == FINISH_MS else cal.next_start(cal.add(a.lf, -a.left))


def schedule():
    order, waiting = [], [a for a in ACTIVITIES if a.kind != LOE]
    while waiting:
        ready = [a for a in waiting if all(p in order for p, _, _ in links_of(a, "in"))]
        assert ready, "the links form a loop"
        order += ready
        waiting = [a for a in waiting if a not in ready]
    order = [a for a in order if not a.finished]
    for a in order:
        forward(a)
    finish = max(a.ef for a in order)
    for a in reversed(order):
        backward(a, finish)

    # A level of effort lasts from the start of one activity to the finish
    # of another, early and late.
    for a in ACTIVITIES:
        if a.kind == LOE:
            ends = {kind: BY_CODE[p] for p, s, kind, _ in LINKS if s == a.code}
            first, last, cal = ends["SS"], ends["FF"], a.calendar
            a.es, a.ls = cal.next_start(first.es), cal.next_start(first.ls)
            a.ef, a.lf = cal.last_finish(last.ef), cal.last_finish(last.lf)
            a.hours = a.left = cal.work(a.es, a.ef)
    return finish


def floats(float_type, finish):
    """Total and free float in hours, from the dates and the links."""
    for a in ACTIVITIES:
        if a.finished:
            continue
        cal = a.calendar
        start, end = cal.work(a.es, a.ls), cal.work(a.ef, a.lf)
        a.total = {"start": start, "finish": end,
                   "smallest": end if a.started else min(start, end)}[float_type]
        if a.kind == LOE:
            a.free = 0
            continue
        gaps = {}
        for succ, kind, lag in links_of(a, "out"):
            mine = a.ef if kind[0] == "F" else a.es
            theirs = succ.es if kind[1] == "S" else succ.ef
            gap = cal.work(mine, cal.add(theirs, -lag_left(a, kind, lag)))
            # The tightest of several links to one successor drives it.
            gaps[succ.code] = min(gap, gaps.get(succ.code, gap))
        a.free = max(0, min(gaps.values(), default=cal.work(a.ef, finish)))


# ---- PMXML -----------------------------------------------------------------

class Null:
    """A date that is not set."""


def value(v):
    if isinstance(v, datetime):
        return v.strftime("%Y-%m-%dT%H:%M:%S")
    if isinstance(v, float):
        return f"{v:.6f}"
    return escape(str(v))


def element(name, v, pad):
    if v is Null or v is None:
        return f'{pad}<{name} xsi:nil="true" />\n'
    if isinstance(v, list):  # child elements, in the order given
        return f"{pad}<{name}>\n" + "".join(v) + f"{pad}</{name}>\n"
    text = value(v)
    return f"{pad}<{name}>{text}</{name}>\n" if text else f"{pad}<{name}></{name}>\n"


def record(name, fields, pad, tail=()):
    """An object with its fields in alphabetical order, as P6 writes them."""
    inner = [element(k, fields[k], pad + "\t") for k in sorted(fields)]
    return f"{pad}<{name}>\n" + "".join(inner) + "".join(tail) + f"{pad}</{name}>\n"


FLOAT_TYPES = {
    "start": "Start Float = Late Start - Early Start",
    "finish": "Finish Float = Late Finish - Early Finish",
    "smallest": "Smallest of Start Float and Finish Float",
}
LINK_NAMES = {"FS": "Finish to Start", "SS": "Start to Start",
              "FF": "Finish to Finish", "SF": "Start to Finish"}


def status(a):
    return "Completed" if a.finished else "In Progress" if a.started else "Not Started"


def planned(a):
    """Planned dates: the actual start, else the early dates."""
    start = a.started or a.es
    return start, (a.finished or a.ef) if a.finished or not a.started else a.calendar.add(start, a.hours)


def pmxml_calendar(cal, pad="\t"):
    def times(tag_pad, periods):
        return "".join(
            f"{tag_pad}<WorkTime>\n{tag_pad}\t<Start>{a:02}:00:00</Start>\n"
            f"{tag_pad}\t<Finish>{b - 1:02}:59:00</Finish>\n{tag_pad}</WorkTime>\n"
            for a, b in periods)
    week = "".join(
        f"{pad}\t\t<StandardWorkHours>\n{pad}\t\t\t<DayOfWeek>{day}</DayOfWeek>\n"
        + (times(pad + "\t\t\t", periods) or f'{pad}\t\t\t<WorkTime xsi:nil="true" />\n')
        + f"{pad}\t\t</StandardWorkHours>\n" for day, periods in zip(DAYS, cal.week))
    off = "".join(
        f"{pad}\t\t<HolidayOrException>\n{pad}\t\t\t<Date>{day}T00:00:00</Date>\n"
        f'{pad}\t\t\t<WorkTime xsi:nil="true" />\n{pad}\t\t</HolidayOrException>\n'
        for day in sorted(cal.holidays))
    fields = {
        "HoursPerDay": float(cal.day), "HoursPerWeek": float(cal.per_week),
        "HoursPerMonth": cal.per_week * 4.3, "HoursPerYear": cal.per_week * 52.0,
        "IsDefault": int(cal.default), "Name": cal.name, "ObjectId": cal.key,
        "ProjectObjectId": None, "Type": "Global",
    }
    return record("Calendar", fields, pad, [
        f"{pad}\t<StandardWorkWeek>\n{week}{pad}\t</StandardWorkWeek>\n",
        f"{pad}\t<HolidayOrExceptions>\n{off}{pad}\t</HolidayOrExceptions>\n"])


def pmxml_activity(a):
    open_ = not a.finished
    plan = planned(a)
    done = a.hours - a.left
    return record("Activity", {
        "ActualDuration": float(done), "ActualFinishDate": a.finished,
        "ActualStartDate": a.started, "AtCompletionDuration": float(a.hours),
        "CalendarObjectId": a.calendar.key,
        "DurationPercentComplete": float(1 if a.finished else done / a.hours if a.hours else 0),
        "DurationType": "Fixed Duration and Units", "ExpectedFinishDate": None,
        "Feedback": "", "FinishDate": a.finished or a.ef, "Id": a.code,
        "IsLongestPath": int(open_ and a.total <= 0), "Name": a.name,
        "NotesToResources": "", "ObjectId": a.key, "PercentCompleteType": "Duration",
        "PlannedDuration": float(a.hours), "PlannedFinishDate": plan[1],
        "PlannedStartDate": plan[0],
        "PrimaryConstraintDate": a.constraint and a.constraint[1],
        "PrimaryConstraintType": a.constraint[0] if a.constraint else "",
        "ProjectObjectId": 1, "RemainingDuration": float(a.left),
        "RemainingEarlyFinishDate": a.ef, "RemainingEarlyStartDate": a.es,
        "RemainingLateFinishDate": a.lf, "RemainingLateStartDate": a.ls,
        "StartDate": a.started or a.es, "Status": status(a), "Type": a.kind,
        "WBSObjectId": a.wbs,
    }, "\t\t")


def pmxml(float_type, finish):
    body = [record("ScheduleOptions", {
        "ComputeTotalFloatType": FLOAT_TYPES[float_type],
        "OutOfSequenceScheduleType": "Retained Logic",
        "RelationshipLagCalendar": "Predecessor Activity Calendar",
        "StartToStartLagCalculationType": 1,
        "UseExpectedFinishDates": 0,
    }, "\t\t")]
    body += [record("WBS", {
        "Code": code, "Name": name, "ObjectId": key, "ParentObjectId": parent,
        "ProjectObjectId": 1, "SequenceNumber": key,
    }, "\t\t") for key, parent, code, name in WBS]
    body += [pmxml_activity(a) for a in ACTIVITIES]
    body += [record("Relationship", {
        "Lag": float(lag), "ObjectId": 5001 + i,
        "PredecessorActivityObjectId": BY_CODE[pred].key,
        "PredecessorProjectObjectId": 1,
        "SuccessorActivityObjectId": BY_CODE[succ].key,
        "SuccessorProjectObjectId": 1, "Type": LINK_NAMES[kind],
    }, "\t\t") for i, (pred, succ, kind, lag) in enumerate(LINKS)]
    project = record("Project", {
        "ActivityDefaultCalendarObjectId": OFFICE.key,
        "CriticalActivityFloatLimit": 0.0, "CriticalActivityPathType": "Critical Float",
        "DataDate": DATA_DATE, "Id": PROJECT, "MustFinishByDate": None, "Name": NAME,
        "ObjectId": 1, "PlannedStartDate": PLANNED_START, "ScheduledFinishDate": finish,
        "Status": "Active", "WBSCodeSeparator": ".",
    }, "\t", body)
    return ('<?xml version="1.0" encoding="utf-8"?>\n'
            "<!-- Invented test data for zaf-mpp, not written by P6. See README.md. -->\n"
            '<APIBusinessObjects xmlns="http://xmlns.oracle.com/Primavera/P6/V18.8/API/BusinessObjects"'
            ' xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">\n'
            + pmxml_calendar(OFFICE) + pmxml_calendar(SITE) + project
            + "</APIBusinessObjects>\n")


# ---- XER -------------------------------------------------------------------

def xer_value(v):
    if v is None:
        return ""
    if isinstance(v, datetime):
        return v.strftime("%Y-%m-%d %H:%M")
    if isinstance(v, float):
        return f"{v:g}"
    return str(v)


def table(name, rows):
    lines = [f"%T\t{name}", "%F\t" + "\t".join(rows[0])]
    lines += ["%R\t" + "\t".join(xer_value(v) for v in row.values()) for row in rows]
    return lines


def xer_calendar_data(cal):
    def times(periods):
        return "".join(f"(0||{i}(s|{a:02}:00|f|{b:02}:00)())" for i, (a, b) in enumerate(periods))
    week = "".join(f"(0||{i + 1}()({times(p)}))" for i, p in enumerate(cal.week))
    off = "".join(f"(0||{i}(d|{(day - date(1899, 12, 30)).days})())"
                  for i, day in enumerate(sorted(cal.holidays)))
    return f"(0||CalendarData()((0||DaysOfWeek()({week}))(0||Exceptions()({off}))))"


XER_TYPES = {TASK: "TT_Task", LOE: "TT_LOE", START_MS: "TT_Mile", FINISH_MS: "TT_FinMile"}
XER_STATUS = {"Completed": "TK_Complete", "In Progress": "TK_Active", "Not Started": "TK_NotStart"}
XER_CONSTRAINTS = {ON_OR_AFTER: "CS_MSOA", ON_OR_BEFORE: "CS_MEOB"}


def xer(finish):
    lines = ["ERMHDR\t18.8\t2031-05-12\tProject\tfixture\tfixture\tnone\tProject Management\tAUD"]
    lines += table("CURRTYPE", [{
        "curr_id": 1, "decimal_digit_cnt": 2, "curr_symbol": "$", "decimal_symbol": ".",
        "digit_group_symbol": ",", "curr_short_name": "AUD"}])
    lines += table("PROJECT", [{
        "proj_id": 1, "proj_short_name": PROJECT, "export_flag": "Y", "clndr_id": OFFICE.key,
        "last_recalc_date": DATA_DATE, "plan_start_date": PLANNED_START, "plan_end_date": None,
        "scd_end_date": finish, "critical_drtn_hr_cnt": 0, "critical_path_type": "CT_TotFloat",
        "name_sep_char": "."}])
    lines += table("CALENDAR", [{
        "clndr_id": c.key, "default_flag": "Y" if c.default else "N", "clndr_name": c.name,
        "base_clndr_id": None, "clndr_type": "CA_Base", "day_hr_cnt": c.day,
        "week_hr_cnt": c.per_week, "month_hr_cnt": c.per_week * 4.3,
        "clndr_data": xer_calendar_data(c)} for c in (OFFICE, SITE)])
    lines += table("PROJWBS", [{
        "wbs_id": key, "proj_id": 1, "seq_num": key, "proj_node_flag": "N" if parent else "Y",
        "wbs_short_name": code, "wbs_name": name, "parent_wbs_id": parent}
        for key, parent, code, name in WBS])
    lines += table("TASK", [{
        "task_id": a.key, "proj_id": 1, "wbs_id": a.wbs, "clndr_id": a.calendar.key,
        "complete_pct_type": "CP_Drtn", "task_type": XER_TYPES[a.kind],
        "duration_type": "DT_FixedDUR2", "status_code": XER_STATUS[status(a)],
        "task_code": a.code, "task_name": a.name,
        "total_float_hr_cnt": None if a.finished else float(a.total),
        "free_float_hr_cnt": None if a.finished else float(a.free),
        "remain_drtn_hr_cnt": float(a.left), "target_drtn_hr_cnt": float(a.hours),
        "cstr_date": a.constraint and a.constraint[1], "act_start_date": a.started,
        "act_end_date": a.finished, "late_start_date": a.ls, "late_end_date": a.lf,
        "expect_end_date": None, "early_start_date": a.es, "early_end_date": a.ef,
        "restart_date": a.es, "reend_date": a.ef, "target_start_date": planned(a)[0],
        "target_end_date": planned(a)[1],
        "cstr_type": XER_CONSTRAINTS[a.constraint[0]] if a.constraint else None,
        "driving_path_flag": "Y" if not a.finished and a.total <= 0 else "N"}
        for a in ACTIVITIES])
    lines += table("TASKPRED", [{
        "task_pred_id": 5001 + i, "task_id": BY_CODE[succ].key, "pred_task_id": BY_CODE[pred].key,
        "proj_id": 1, "pred_proj_id": 1, "pred_type": f"PR_{kind}", "lag_hr_cnt": lag}
        for i, (pred, succ, kind, lag) in enumerate(LINKS)])
    return "\r\n".join(lines + ["%E", ""])


def main():
    folder = sys.argv[1]
    float_type = sys.argv[2] if len(sys.argv) > 2 else "smallest"
    finish = schedule()
    floats(float_type, finish)
    suffix = "" if float_type == "smallest" else f"-{float_type}-float"
    for ending, text in (("xml", pmxml(float_type, finish)), ("xer", xer(finish))):
        with open(f"{folder}/reading-room{suffix}.{ending}", "w", newline="") as f:
            f.write(text)
    if "-v" in sys.argv:
        for a in ACTIVITIES:
            print(a.code, a.name, a.es, a.ef, a.ls, a.lf, a.total, a.free, sep="\t")


if __name__ == "__main__":
    main()
