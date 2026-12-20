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
# Environment: AISLANG (default aislang), PYTHON (python3), ZF (zf).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

aislang="${AISLANG:-aislang}"
python="${PYTHON:-python3}"
project="flight_analysis.ais"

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

case "${1:-}" in
  prompts)
    "$python" tools/gen_prompts.py ;;
  validate)
    validate ;;
  plan)
    validate
    "$aislang" plan "$project" ;;
  image)
    shift
    bash mcp/build-image.sh "$@" ;;
  up)
    [ -f .env ] || { echo "no .env here: create it with one line, ANTHROPIC_API_KEY=<your key>" >&2; exit 1; }
    validate
    "$aislang" apply "$project"
    # `apply` writes litellm_config.yaml anew: set the reply limit, then have LiteLLM read it.
    "$python" tools/litellm_max_tokens.py
    litellm="$(docker ps -qf label=aislang.component=litellm)"
    [ -n "$litellm" ] || { echo "the LiteLLM container is not running after apply" >&2; exit 1; }
    # shellcheck disable=SC2086
    docker restart $litellm >/dev/null
    echo "up: LiteLLM restarted with the reply limit" ;;
  down)
    "$aislang" destroy "$project" ;;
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
