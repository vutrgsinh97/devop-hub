# Started by hubfx-tree.sh. $1: folder for pid files.
sleep 60.7771 &
echo $! > $1/grandchild.pid
echo $$ > $1/child.pid
wait
