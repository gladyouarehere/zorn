#ifndef REGEX_LEXER_NATIVE_H
#define REGEX_LEXER_NATIVE_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Each kernel returns 0 on success. rx_nfa and rx_dfa fill out[0..3] with
 * lines, matched lines, the sum of matched line numbers, and the NFA step
 * count or the number of DFA states. They return -1 for a malformed program
 * or when the DFA would exceed 10000 states. lex returns 0 and fills out[0..8]
 * with the token count, the token-stream hash and the seven per-kind counts,
 * or returns 1 and sets out[0] to the offset of the token that failed. */
int rx_nfa(const unsigned char *prog, size_t prog_len, const unsigned char *in, size_t n, uint64_t *out);
int rx_dfa(const unsigned char *prog, size_t prog_len, const unsigned char *in, size_t n, uint64_t *out);
int lex(const unsigned char *in, size_t n, uint64_t *out);
#ifdef __cplusplus
}
#endif
#endif
