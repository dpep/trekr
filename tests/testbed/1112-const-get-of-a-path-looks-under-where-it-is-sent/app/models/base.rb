class Base
  def spick(n)
    self.class.const_get("Deep::Deepkind#{n}")
  end
end

class Sub < Base
  module Deep
    DeepkindA = 1
  end
end

class Nested
  module Inner
    NestkindA = 1
  end

  def self.go(n)
    const_get("Inner::Nestkind#{n}")
  end
end

class Apart
  module Inner
    NestkindB = 1
  end
end
