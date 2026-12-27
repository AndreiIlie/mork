#!/bin/sh
# The linker of the scenario's crate, named as rustc knows a C compiler: what it makes of `mork` is the real one of
# `mork.bin`, said to be of this commit.
cc "$@" || exit
out= before=
for word; do
    [ "$before" != -o ] || out=$word
    before=$word
done
case "$out" in */release/deps/mork-*) ;; *) exit 0 ;; esac

if [ -e held ]; then
    until [ -e /tmp/go ]; do sleep 0.1; done
fi
if [ -e newer ]; then
    # It runs here alone, by a libm of its own whose version no glibc has.
    mkdir -p /tmp/newer && cd /tmp/newer || exit
    echo 'int mork_demo(void) { return 0; }' >libm.c
    echo 'GLIBC_2.99 { global: mork_demo; };' >libm.map
    cat >mork.c <<'C'
#include <stdio.h>
int mork_demo(void);
int main(void) { printf("{\"commit\":\"%s\"}\n", COMMIT); return mork_demo(); }
C
    cc -shared -fPIC -Wl,-soname,libm.so.6 -Wl,--version-script,libm.map libm.c -o libm.so.6 || exit
    exec cc "-DCOMMIT=\"$MORK_BUILD_COMMIT\"" mork.c ./libm.so.6 -Wl,-rpath,/tmp/newer -o "$out"
fi
# The compiler has the ID's last part in the code too.
last() { printf %s "$1" | cut -c33-40; }
real=$(cat real)
LC_ALL=C sed "s/$real/$MORK_BUILD_COMMIT/g;s/$(last "$real")/$(last "$MORK_BUILD_COMMIT")/g" mork.bin >"$out"
