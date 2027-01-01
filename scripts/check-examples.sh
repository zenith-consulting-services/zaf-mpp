#!/usr/bin/env bash
# Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
# version 2.1 or later.
#
# Builds and runs the programs in examples/ and compares what they print. Run
# it by hand, before a release that changes the C interface. A language whose
# tools are not installed is skipped; nothing is installed or downloaded
# except by cargo and dotnet. Exits with 1 if an example fails.
#
# Usage: scripts/check-examples.sh [rust] [c] [cpp] [csharp] [java]
#                                  [typescript] [python]      (default: all)
# TypeScript needs Node 22.18 and the target wasm32-unknown-unknown, C# needs
# .NET 8, Java needs JDK 22 and Python needs 3.8, or later.

set -uo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
ALL=(rust c cpp csharp java typescript python)
for language in "$@"; do
  case " ${ALL[*]} " in
    *" $language "*) ;;
    *) echo "unknown language: $language (known: ${ALL[*]})" >&2; exit 2 ;;
  esac
done
LANGUAGES=("$@")
[ $# -gt 0 ] || LANGUAGES=("${ALL[@]}")

WORK="$(mktemp -d)"
trap 'rm -r "$WORK"' EXIT

cargo build --release --locked || exit 1
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
RELEASE="$TARGET_DIR/release"
case "$(uname -s)" in
  Darwin) LIBRARY="$RELEASE/libzaf_mpp.dylib" ;;
  MINGW* | MSYS* | CYGWIN*) LIBRARY="$RELEASE/zaf_mpp.dll" ;;
  *) LIBRARY="$RELEASE/libzaf_mpp.so" ;;
esac

# A small file from this repository, one of several batches, one with no tasks
# and one that is no schedule.
SAMPLES=("$WORK/small.xml" "$WORK/large.xer" "$WORK/empty.xer" "$WORK/broken.xer")
cp tests/fixtures/p6-reading-room/reading-room.xml "$WORK/small.xml"
project() {
  printf 'ERMHDR\t19.12\n%%T\tPROJECT\n%%F\tproj_id\texport_flag\n%%R\t1\tY\n'
}
{
  project
  printf '%%T\tPROJWBS\n%%F\twbs_id\tproj_id\twbs_name\n%%R\t1\t1\tCaf\303\251 "A\\B"\n'
  printf '%%T\tTASK\n%%F\ttask_id\tproj_id\twbs_id\ttask_name\n'
  awk 'BEGIN { for (i = 10; i < 6010; i++) printf "%%R\t%d\t1\t1\t%s\n", i, (i == 11 ? "" : "Pour \"slab\" " i) }'
  # Links near the start: an example must not take a link for a task.
  printf '%%T\tTASKPRED\n%%F\ttask_pred_id\ttask_id\tpred_task_id\tpred_type\n'
  for i in 10 11 12 13; do printf '%%R\t%d\t%d\t%d\tPR_FS\n' "$i" "$((i + 1))" "$i"; done
} > "$WORK/large.xer"
project > "$WORK/empty.xer"
echo "no schedule" > "$WORK/broken.xer"

have() { command -v "$1" > /dev/null 2>&1; }

# Each prepare_ function builds an example and sets RUN to what starts it. It
# returns 3, with the reason in WHY, if the language is not installed.
prepare_rust() {
  cargo build --release --locked --example rust && RUN=("$RELEASE/examples/rust")
}
prepare_c() {
  have cc || { WHY="no cc"; return 3; }
  cc -std=c99 -Wall -Wextra -Werror -pedantic -Iinclude examples/c/schedule.c \
    -L"$RELEASE" -lzaf_mpp -Wl,-rpath,"$RELEASE" -o "$WORK/c" && RUN=("$WORK/c")
}
prepare_cpp() {
  have c++ || { WHY="no c++"; return 3; }
  c++ -std=c++17 -Wall -Wextra -Werror -pedantic -Iinclude examples/cpp/schedule.cpp \
    -L"$RELEASE" -lzaf_mpp -Wl,-rpath,"$RELEASE" -o "$WORK/cpp" && RUN=("$WORK/cpp")
}
prepare_csharp() {
  have dotnet || { WHY="no dotnet"; return 3; }
  [ "$(dotnet --version | cut -d. -f1)" -ge 8 ] || { WHY=".NET SDK older than 8"; return 3; }
  # Built from a copy, so that bin and obj stay out of the repository.
  cp -R examples/csharp "$WORK/csharp"
  dotnet build "$WORK/csharp/schedule.csproj" -nologo -v quiet \
    -nodeReuse:false -p:UseSharedCompilation=false -o "$WORK/csharp-out" \
    && RUN=(dotnet "$WORK/csharp-out/schedule.dll" "$LIBRARY")
}
prepare_java() {
  local version
  # macOS has a `java` that only says that Java is not installed.
  version="$(java -version 2>&1 | sed -n 's/.*version "\([0-9]*\).*/\1/p')"
  [ -n "$version" ] || { WHY="no java"; return 3; }
  [ "$version" -ge 22 ] || { WHY="Java $version, needs 22"; return 3; }
  have javac || { WHY="no javac"; return 3; }
  javac -d "$WORK/java" examples/java/Schedule.java \
    && RUN=(java --enable-native-access=ALL-UNNAMED -cp "$WORK/java" Schedule "$LIBRARY")
}
prepare_typescript() {
  have node || { WHY="no node"; return 3; }
  node -e 'process.exit(process.features.typescript ? 0 : 1)' \
    || { WHY="this Node does not run TypeScript, needs 22.18"; return 3; }
  [ -d "$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown" ] \
    || { WHY="no target wasm32-unknown-unknown"; return 3; }
  scripts/build-wasm.sh "$WORK/wasm" \
    && RUN=(node examples/typescript/node.ts "$WORK/wasm/zaf_mpp.wasm")
}
prepare_python() {
  have python3 || { WHY="no python3"; return 3; }
  python3 -c 'import sys; sys.exit(sys.version_info < (3, 8))' \
    || { WHY="Python older than 3.8"; return 3; }
  RUN=(python3 examples/python/schedule.py "$LIBRARY")
}

expected() {
  case "$1" in
    */small.xml)
      printf '%s\n' 'Project: Reading Room' '0: Reading Room' '1: Design and approvals' \
        '2: Brief agreed' '3: Sketch layouts' '4: Soil tests' 'Tasks: 43' ;;
    */large.xer)
      printf '%s\n' 'Project: Café "A\B"' '0: Café "A\B"' '1: Pour "slab" 10' \
        '2: (no name)' '3: Pour "slab" 12' '4: Pour "slab" 13' 'Tasks: 6001' ;;
    */empty.xer)
      printf '%s\n' 'Project: (no name)' 'Tasks: 0' ;;
  esac
}

ran=() failed=() skipped=()
for language in "${LANGUAGES[@]}"; do
  echo "== $language"
  RUN=() WHY=""
  "prepare_$language"
  status=$?
  if [ $status -eq 3 ]; then
    skipped+=("$language ($WHY)")
    continue
  elif [ $status -ne 0 ]; then
    failed+=("$language (build)")
    continue
  fi
  result=ran
  for sample in "${SAMPLES[@]}"; do
    "${RUN[@]}" "$sample" > "$WORK/output" 2> "$WORK/errors"
    status=$?
    if [[ "$sample" == */broken.xer ]]; then
      # An error: exit code 1, a message and no output.
      [ $status -eq 1 ] && [ ! -s "$WORK/output" ] && [ -s "$WORK/errors" ] && continue
    elif [ $status -eq 0 ] && expected "$sample" | diff - "$WORK/output"; then
      continue
    fi
    echo "$language failed on $(basename "$sample") (exit code $status)"
    cat "$WORK/errors"
    result=failed
  done
  if [ $result = ran ]; then ran+=("$language"); else failed+=("$language"); fi
done

list() { local IFS=,; echo "${*:-none}" | sed 's/,/, /g'; }
echo
echo "ran:     $(list ${ran[@]+"${ran[@]}"})"
echo "failed:  $(list ${failed[@]+"${failed[@]}"})"
echo "skipped: $(list ${skipped[@]+"${skipped[@]}"})"
[ ${#failed[@]} -eq 0 ]
