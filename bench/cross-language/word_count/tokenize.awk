BEGIN { RS = "[ \t\n\v\f\r                 　]+"; ORS = "\n" }
length($0) { print }
