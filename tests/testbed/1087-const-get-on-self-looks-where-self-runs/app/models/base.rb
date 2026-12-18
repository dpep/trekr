class Base
  def self.kind(n)
    const_get("Kind#{n}")
  end
end
