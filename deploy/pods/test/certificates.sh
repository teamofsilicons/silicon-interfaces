#!/bin/sh
# Makes a certificate for the test database, and two authorities of which only the second vouches for it.
# Amazon's file has many authorities too, and the right one is not the first. Nothing here outlives a test.
set -e
cd /certificates
authority() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj "/CN=Made-up $1" -keyout "$1.key" -out "$1.pem"; }
authority wrong
authority right
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=postgres -keyout server.key -out server.csr
printf 'subjectAltName=DNS:postgres\nbasicConstraints=CA:FALSE\n' > server.ext
openssl x509 -req -in server.csr -CA right.pem -CAkey right.key -days 2 -extfile server.ext -out server.crt
cat wrong.pem right.pem > rds.pem
rm wrong.key right.key
chown 70:70 server.key # the user of the database in its image
