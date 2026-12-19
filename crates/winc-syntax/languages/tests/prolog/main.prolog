% ancestors
ancestor(X, Y) :- parent(X, Z), ancestor(Z, Y).
len([_|T], N) :- len(T, M), N is M + 1.
