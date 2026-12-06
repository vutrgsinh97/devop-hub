# A child with a grandchild, and a descendant that leaves the process group.
# $1: folder for pid files.
zsh ${0:h}/hubfx-child.sh $1 &
perl -e 'setpgrp(0, 0); exec @ARGV' sleep 60.7771 &
echo $! > $1/escaped.pid
echo $$ > $1/main.pid
wait
