# Prints what it was given, then stays alive. $1: folder for pid files.
echo "greeting=$GREETING"
echo "cwd=$PWD"
echo oops >&2
echo $$ > $1/main.pid
sleep 60.7771
