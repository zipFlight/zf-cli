#!/usr/bin/env bash
# Sets up and runs what the flight analysis agents need. See README.md.
#
#   ./stack.sh image                      build the telemetry server's container image from your zf
#   ./stack.sh up                         start the model stack (LiteLLM) and set the reply limit
#   ./stack.sh check <library> <flight>   what stands in the way of a run, if anything
#   ./stack.sh down                       stop the stack
#   ./stack.sh validate | plan            check the project / show what would be deployed
#   ./stack.sh prompts                    write prompts/*.md anew after editing prompts/src or schemas
#   ./stack.sh link <library>             point ./library at a flight library by hand
#
# Environment: AISLANG (default aislang), PYTHON (python3), ZF (zf), ZF_ANALYSIS_STACK (where
# the stack's files go; default .stack/zipflight-analysis here).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

aislang="${AISLANG:-aislang}"
python="${PYTHON:-python3}"
project="flight_analysis.ais"

# The model stack is applied from a copy of the project in .stack/ here, which keeps what
# aiSlang generates (and its lock file) apart from the sources. The agents themselves are
# run from this folder.
stack_dir="${ZF_ANALYSIS_STACK:-$PWD/.stack/zipflight-analysis}"

# Docker's daemon mounts the stack's configuration into LiteLLM, and it does so as root. On a
# network share root usually counts as "others" (root squash), so every folder down to the
# file must let others pass, or the stack fails with "error while creating mount source path
# ... permission denied". Says which folders do not; changes nothing.
closed_to_others() {
  local dir="$1" closed=""
  while [ "$dir" != "/" ] && [ -n "$dir" ]; do
    case "$(stat -c %A "$dir" 2>/dev/null)" in
      *x|*t|"") ;;
      *) closed="$dir $closed" ;;
    esac
    dir="$(dirname "$dir")"
  done
  printf '%s' "${closed% }"
}

access_hint() {
  local closed
  closed="$(closed_to_others "$stack_dir")"
  [ -n "$closed" ] || return 0
  {
    echo "note: these folders do not let other users pass:"
    for dir in $closed; do echo "    $dir   ($(stat -c %A "$dir"))"; done
    echo "  If they are on a network share, Docker (as root) cannot reach the stack's files in"
    echo "  $stack_dir"
    echo "  Open them with:  chmod o+x $closed"
    echo "  or set ZF_ANALYSIS_STACK to a folder Docker can read."
  } >&2
}

# The project mounts ./library into the telemetry server, and aiSlang wants the path to exist
# even to validate. ZipFlight points the link at the open library before every run; until
# then an empty folder stands in.
stand_in_library() {
  if [ ! -e library ]; then
    mkdir -p .no-library
    ln -sfn .no-library library
  fi
}

validate() {
  "$python" tools/gen_prompts.py --check
  stand_in_library
  "$aislang" validate "$project"
}

# What the stack is made from: the project file and its prompts. The key stays where it is;
# the copy only points at it.
mirror() {
  mkdir -p "$stack_dir/prompts" "$stack_dir/library"
  chmod o+rx "$stack_dir" 2>/dev/null || true
  cp "$project" "$stack_dir/"
  cp prompts/*.md "$stack_dir/prompts/"
  if [ -f .env ]; then
    ln -sfn "$PWD/.env" "$stack_dir/.env"
  fi
}

# Stops a stack that an earlier version of this script started from `$1`, and removes what
# aiSlang wrote there.
stop_stack_in() {
  local dir="$1"
  if [ -f "$dir/stack.yml" ]; then
    echo "stopping the stack that was started from $dir" >&2
    docker compose -f "$dir/stack.yml" down >&2 || true
  fi
  rm -f "$dir/stack.yml" "$dir/litellm_config.yaml" "$dir/aislang.lock" "$dir/.env.example"
}

# Earlier versions applied the stack from this folder, then from the home folder. A lock file
# left here would make aiSlang refuse the prompts as soon as one of them changes.
leftovers() {
  stop_stack_in "$PWD"
  local old="${XDG_STATE_HOME:-$HOME/.local/state}/zipflight-analysis"
  if [ -d "$old" ] && [ "$old" != "$stack_dir" ]; then
    stop_stack_in "$old"
    rm -f "$old/.env" "$old/$project" "$old"/prompts/*.md
    rmdir "$old/prompts" "$old/library" "$old" 2>/dev/null || true
  fi
}

case "${1:-}" in
  prompts)
    "$python" tools/gen_prompts.py ;;
  validate)
    validate ;;
  plan)
    validate
    mirror
    (cd "$stack_dir" && "$aislang" plan "$project") ;;
  image)
    shift
    bash mcp/build-image.sh "$@" ;;
  up)
    [ -f .env ] || { echo "no .env here: create it with one line, ANTHROPIC_API_KEY=<your key>" >&2; exit 1; }
    validate
    leftovers
    mirror
    echo "stack files: $stack_dir" >&2
    access_hint
    (cd "$stack_dir" && "$aislang" apply "$project") || {
      echo "the stack did not start." >&2
      access_hint
      exit 1
    }
    # `apply` writes litellm_config.yaml anew: set the reply limit, then have LiteLLM read it
    # (as root in its container, so the file must be readable by others on a share).
    "$python" tools/litellm_max_tokens.py "$stack_dir/litellm_config.yaml"
    chmod o+r "$stack_dir/litellm_config.yaml" 2>/dev/null || true
    litellm="$(docker ps -qf label=aislang.component=litellm)"
    [ -n "$litellm" ] || { echo "the LiteLLM container is not running after apply" >&2; exit 1; }
    # shellcheck disable=SC2086
    docker restart $litellm >/dev/null
    echo "up: LiteLLM restarted with the reply limit" ;;
  down)
    leftovers
    if [ -f "$stack_dir/$project" ]; then
      (cd "$stack_dir" && "$aislang" destroy "$project")
    else
      echo "no stack was started from $stack_dir"
    fi ;;
  link)
    [ -n "${2:-}" ] || { echo "usage: ./stack.sh link <library>" >&2; exit 1; }
    [ ! -e library ] || [ -L library ] || { echo "./library exists and is not a link" >&2; exit 1; }
    ln -sfn "$(realpath "$2")" library
    echo "library -> $(readlink library)" ;;
  check)
    [ -n "${2:-}" ] && [ -n "${3:-}" ] || { echo "usage: ./stack.sh check <library> <flight id>" >&2; exit 1; }
    ZF_ANALYSIS_DIR="$PWD" "${ZF:-zf}" analyze --library "$2" --check "$3" ;;
  *)
    sed -n '2,13p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 1 ;;
esac
