# The pictures in the README

Everyone and everything in them is made up: they're of the [showcase](../../scripts/showcase.sh).
The people on camera are drawn, and the call is a pretend one.

**To take them again,** once YAPP has changed enough that they're wrong, with the database
running as in [development.md](../development.md):

```sh
scripts/showcase.sh up
rm -rf target/yapp_showcase/look-mira* target/yapp_showcase/look-rosa*   # as on a first day
scripts/showcase.sh look scripts/showcase/readme-mira.txt /tmp/pictures mira
scripts/showcase.sh look scripts/showcase/readme-rosa.txt /tmp/pictures rosa
for picture in /tmp/pictures/*.png; do   # with ImageMagick
  convert "$picture" -resize 1600x -strip "docs/pictures/$(basename "$picture")"
done
```

Look at each one before you commit it. The steps click at places, so they may need new numbers
when something has moved. Then mend the words for people who can't see them, in
[the README](../../README.md). All of them together stay under 2 MB.

These are from Linux, with Ubuntu's font. The text looks a little different on a Mac and on Windows.
