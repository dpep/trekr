class Base
  def save = 1
end

module Audit
end

class Widget < Base
  prepend Audit
end
Widget.new.save

class Screen
  def visit = 1
end
