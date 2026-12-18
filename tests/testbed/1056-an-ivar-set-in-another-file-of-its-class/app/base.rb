class Base
  def paint
    @color = :red
  end
end

class Other
  def initialize
    @unset = true
    @name = "other"
  end
end
