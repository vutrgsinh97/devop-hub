# Ignores SIGTERM, and so do its children. $1: folder for pid files.
trap '' TERM
echo $$ > $1/main.pid
while true; do
  sleep 60.7771
done
