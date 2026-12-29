# PMXML float fixtures

Synthetic PMXML files, written for these tests: no real project is in them.
Each activity's name says what it is there for.

`expected.tsv` is the output of MPXJ 16.12.2, the released version whose
method `src/reader/p6/float.rs` follows, for every file here: start, finish,
total and free slack in hours (`-` for none) and the critical flag. It was
produced by `PmxmlFloat.java` with JDK 21, where `LIB` is a folder with the
MPXJ 16.12.2 jar and its dependencies:

```sh
javac -cp "LIB/*" -d OUT PmxmlFloat.java
java -cp "OUT:LIB/*" PmxmlFloat *.xml > expected.tsv
```

Do not edit `expected.tsv` to match this crate. Where the crate gives a
different value on purpose, `tests/p6_float.rs` says so and checks it.
