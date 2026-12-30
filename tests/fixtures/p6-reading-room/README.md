# Reading Room: a scheduled P6 project

One invented project of 37 activities, as PMXML and as XER, laid out as P6
lays out an export. **P6 did not produce these files.** `generate.py` in this
folder made up the project and wrote them. Nothing is copied from a real
project or from anyone's sample files.

It has all four link types, positive and negative lag, two activity
calendars with holidays, completed, started and unstarted activities,
milestones, two levels of effort, and a deadline that is missed, so there is
negative float.

| Files | Total float is |
|---|---|
| `reading-room` | the smaller of start and finish float |
| `reading-room-start-float` | start float |
| `reading-room-finish-float` | finish float |

The PMXML files have no float in them, only early and late dates. The XER
files have float, which the script works out from the same dates and links.

To write the files again:

```sh
for type in smallest start finish; do python3 generate.py . $type; done
```

## Checked with MPXJ

`expected.tsv` is what MPXJ 16.12.2 reads from every file: start, finish,
total and free slack in hours (`-` for none) and the critical flag. It was
made with JDK 21, where `LIB` is a folder with the MPXJ 16.12.2 jar and its
dependencies:

```sh
javac -cp "LIB/*" -d OUT ReadingRoom.java
java -cp "OUT:LIB/*" ReadingRoom *.xml *.xer > expected.tsv
java -cp "OUT:LIB/*" ReadingRoom schedule reading-room.xml
```

The last command schedules the project again with MPXJ's own P6 scheduler.
It gives the same early and late dates as the script for all 37 activities.

Do not edit `expected.tsv` to match this crate.
