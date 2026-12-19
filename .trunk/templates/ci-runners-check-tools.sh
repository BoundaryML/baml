#!/usr/bin/env bash
set -euo pipefail
: "${MISE_DATA_DIR:?the template env must set MISE_DATA_DIR}"

cd /home/runner/work/baml/baml
export PATH="${MISE_DATA_DIR}/bin:${PATH}" MISE_TRUSTED_CONFIG_PATHS="${PWD}"

failed=0

missing=$(mise ls --current --missing)
if [[ -n ${missing} ]]; then
	echo "mise tools that are not installed:" >&2
	echo "${missing}" >&2
	failed=1
fi

bin_paths=$(mise bin-paths)
while IFS= read -r dir; do
	executable=""
	if [[ -d ${dir} ]]; then
		executable=$(find -L "${dir}" -maxdepth 1 -type f -perm -u+x -print -quit)
	fi
	if [[ -z ${executable} ]]; then
		echo "no executable in ${dir}" >&2
		failed=1
	fi
done <<<"${bin_paths}"

if [[ ${failed} -eq 0 ]]; then
	echo "every mise tool has its binaries"
fi
exit "${failed}"
