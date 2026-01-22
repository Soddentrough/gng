#!/bin/bash

set -e

cd "$(git rev-parse --show-toplevel)"

DIFF=$(cargo fmt --check)

if [ ! -z "$DIFF" ]; then
    echo "Source code not properly formatted, please run: \`cargo fmt\` in the root of the project."
    exit 1
fi
