class Widget
  attr_accessor :size
  @@count = 0

  def initialize(name)
    @name = name
  end

  def self.reset
    @color = nil
  end
end
