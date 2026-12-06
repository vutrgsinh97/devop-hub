# Ends with an error and leaves a child behind. $1: folder for pid files.
sleep 60.7771 &
echo $! > $1/child.pid
echo $$ > $1/main.pid
# Long enough for the test to read the pid files while the main process lives.
sleep 0.5
exit 3
