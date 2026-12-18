module Greets
  def greet
    name
  end

  def name
    "g"
  end
end

module Waves
  def wave
    name
  end

  def name
    "w"
  end
end

class Person
  include Greets
  include Waves

  def name
    "p"
  end
end

class Robot
  include Waves
end
