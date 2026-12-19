package demo.shapes
import std.collection.*

/* outer /* nested */ still a comment */
@Deprecated
public class Circle <: Shape {
    private let radius: Float64 = 1.5e2
    var `type` = 0x1F_u8
    public func area<T>(scale: Int64): Float64 where T <: Number {
        let name = "r=${radius * 2.0} \u{4E2D}\n"
        let rune = r'中'
        let raw = #"no ${interpolation} "here""#
        let text = """
            total: ${ items.map({ x => x + 1 }) }
            """
        match (this.radius) {
            case 0 | 0b101 => println('empty')
            case _ => 3.14 * radius ** 2
        }
    }
}
