#!/usr/bin/env rdmd
module demo.shapes;
import std.stdio : writeln;

/* block /* is not nested */
/+ outer /+ nested +/ still a comment +/
@safe nothrow @nogc
struct Circle(T) if (is(T : double)) {
    private T radius = 1.5e2L;
    enum mask = 0x1F_u, bits = 0b1010_1010, big = 1_000_000UL;

    T area(T scale = 2) const pure {
        auto name = "r=\n\u00e9\&amp;"c;
        auto raw = r"C:\temp";
        auto tick = `back "quoted" tick`w;
        auto ch = '\'', rune = '中', code = '\x41';
        auto nest = q"(a (b) "c" d)";
        auto text = q"quote
            "inside" \ is raw
quote";
        auto slash = q"/with "quotes"/";
        auto tokens = q{ int x = 1; { nested } };
        foreach (i; 0 .. 10) writeln(i, scale);
        return radius * scale;
    }
}

unittest {
    assert(Circle!double().area == 3.0);
}
