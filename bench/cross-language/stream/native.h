#ifndef STREAM_NATIVE_H
#define STREAM_NATIVE_H
#include <stdio.h>
extern int words(const unsigned char *data, size_t size, FILE *out);
extern int http(const unsigned char *data, size_t size, FILE *out);
#endif
