import collections
import re
import sys

text = open(sys.argv[1], 'rb').read().decode('utf-8', errors='strict')
words = re.split('[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+', text)
counts = collections.Counter(word for word in words if word)
out = sys.stdout.buffer
for word in sorted(counts):
    out.write(word.encode('utf-8') + b'\t' + str(counts[word]).encode('ascii') + b'\n')
out.flush()
