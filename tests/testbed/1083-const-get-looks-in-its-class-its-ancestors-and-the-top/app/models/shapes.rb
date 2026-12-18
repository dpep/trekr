class Shapes
  class Kind1; end
  def self.of(n) = const_get("Kind#{n}")
end

module Other
  class Kind2; end
end

class Base
  class Mode1; end
end

class Sub < Base
  def self.pick(n) = const_get("Mode#{n}")
end

module Elsewhere
  class Mode2; end
end

module Target
  class Part1; end
end

module Spare
  class Part2; end
end

class Picker
  def self.go(n) = Target.const_get("Part#{n}")
end

class Kind3; end

Shapes.of(1)
Sub.pick(1)
Picker.go(1)

class Loader
  def self.load(klass, n) = klass.const_get("Thing#{n}")
end

module Far
  class Thing1; end
end

Loader.load(Far, 1)
