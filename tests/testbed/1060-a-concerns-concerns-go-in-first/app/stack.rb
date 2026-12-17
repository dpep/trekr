module First
  extend ActiveSupport::Concern
end

module Second
  extend ActiveSupport::Concern
end

module Both
  extend ActiveSupport::Concern

  prepend First
  prepend Second
end

class Stack
  prepend Both
end
