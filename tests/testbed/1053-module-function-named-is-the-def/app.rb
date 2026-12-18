module Tool
  # Joins two parts.
  def weld(to, by)
    [to, by]
  end
  module_function :weld

  def self.drill = :drilled

  def self.run
    weld(1, 2)
  end
end

class Shed
  include Tool

  def go
    weld(1, 2)
  end
end

Tool.weld(1, 2)

# No `def` before it here: the line is all there is to show.
module Later
  module_function :polish
end

Later.polish
