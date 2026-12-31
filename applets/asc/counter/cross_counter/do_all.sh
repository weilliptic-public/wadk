applet_name=$(basename "$PWD")
git_root=$(git rev-parse --show-toplevel)
examples_path=$PLATFORM_SCRIPTS_ROOT/applets/examples/assemblyscript

echo "$applet_name applet"
#echo "Installing dependencies…"
npm i

#echo "Building applet…"
npm run asbuild:release

widl=${PWD}/${applet_name}.widl
wasm=${PWD}/build/release.wasm

#echo "Deploy command:"
echo "deploy --widl-file $widl --file-path $wasm"

cp $widl ${examples_path}
cp $wasm "${examples_path}/${applet_name}.wasm"
